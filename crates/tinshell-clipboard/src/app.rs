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
mod tests {
    use super::*;
    use crate::capture::CaptureBackend;
    use crate::picker::ClipboardWriteError;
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

    fn env_at(dir: &std::path::Path, development: bool) -> MapEnv {
        let mut env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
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
        if development {
            env.insert("TINSHELL_DEV", "1");
        }
        env
    }

    fn app_at(dir: &std::path::Path) -> ClipboardApp {
        let env = env_at(dir, true);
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

    fn production_app_at(dir: &std::path::Path) -> ClipboardApp {
        let env = env_at(dir, false);
        let paths = Paths::resolve(&env).unwrap();
        ClipboardApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::production("clipboard"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    fn set_capture_config(dir: &std::path::Path, capture: bool) {
        let config_dir = dir.join("config/tinshell");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("clipboard.json"),
            format!("{{\"capture\": {capture}}}\n"),
        )
        .unwrap();
    }

    fn write_fake_clipboard_tools(dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let bin = dir.join("fake-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let paste = r#"#!/bin/sh
printf 'wl-paste %s\n' "$*" >> "$TINSHELL_CLIPBOARD_FAKE_MARKER"
case "$1" in
  --watch)
    printf 'changed\n'
    exec sleep 5
    ;;
  --list-types)
    printf 'text/plain\n'
    ;;
  --type)
    ;;
  *)
    printf 'fake live selection\n'
    ;;
esac
"#;
        let copy = r#"#!/bin/sh
printf 'wl-copy %s\n' "$*" >> "$TINSHELL_CLIPBOARD_FAKE_MARKER"
cat >/dev/null
"#;
        let timeout = "#!/bin/sh\nshift\nexec \"$@\"\n";
        for (name, body) in [("wl-paste", paste), ("wl-copy", copy), ("timeout", timeout)] {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&path, permissions).unwrap();
        }
        bin
    }

    fn spawn_child_test(
        test_name: &str,
        child_var: &str,
        dir: &std::path::Path,
        marker: &std::path::Path,
    ) -> (bool, String, String) {
        let bin = dir.join("fake-bin");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let output = std::process::Command::new("timeout")
            .arg("30")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env(child_var, "1")
            .env("TINSHELL_CLIPBOARD_TEST_DIR", dir)
            .env("TINSHELL_CLIPBOARD_FAKE_MARKER", marker)
            .env("PATH", path)
            .env_remove("TINSHELL_DEV")
            .env_remove("TINSHELL_HOST_INSTANCE")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    #[derive(Default)]
    struct Stub {
        types: Vec<String>,
        text: Option<String>,
        files: Option<Vec<String>>,
        claimed_text: Vec<String>,
        claimed_files: Vec<Vec<String>>,
        claimed_images: Vec<(ImageExt, Vec<u8>)>,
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
        files: Vec<Vec<String>>,
        images: Vec<(ImageExt, Vec<u8>)>,
    }

    impl ClipboardWriter for StubWriter {
        fn copy_text(&mut self, text: &str) -> Result<(), ClipboardWriteError> {
            self.texts.push(text.to_string());
            Ok(())
        }

        fn copy_files(&mut self, paths: &[String]) -> Result<(), ClipboardWriteError> {
            self.files.push(paths.to_vec());
            Ok(())
        }

        fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) -> Result<(), ClipboardWriteError> {
            self.images.push((ext, bytes.to_vec()));
            Ok(())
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
            if self.types.is_empty() {
                vec!["text/plain".to_string()]
            } else {
                self.types.clone()
            }
        }

        fn read_text(&mut self) -> Option<String> {
            self.text.clone()
        }

        fn read_files(&mut self) -> Option<Vec<String>> {
            self.files.clone()
        }

        fn read_image(&mut self, _kind: ImageExt) -> Option<Vec<u8>> {
            None
        }

        fn claim_text(&mut self, text: &str) {
            self.claimed_text.push(text.to_string());
        }

        fn claim_files(&mut self, paths: &[String]) {
            self.claimed_files.push(paths.to_vec());
        }

        fn claim_image(&mut self, bytes: &[u8], kind: ImageExt) {
            self.claimed_images.push((kind, bytes.to_vec()));
        }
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
        assert!(!app.capture_enabled);
        assert!(app.capture_configured);
        assert!(app.capture_isolated);
        assert_eq!(app.capture_disabled_reason(), Some("development-isolation"));
        assert!(app.capture_settings().persist_images);
        assert_eq!(app.capture_settings().max_entries, 100);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn probe_capture_updates_store_and_capture_state() {
        let dir = scratch("probe");
        let mut app = production_app_at(&dir);
        assert!(app.capture_enabled);
        assert_eq!(app.capture_disabled_reason(), None);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 5000,
        };
        app.capture.start(&app.store, clock);
        let mut stub = Stub {
            text: Some("fixture".to_string()),
            ..Default::default()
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
    fn idle_poll_hook_reads_no_history_or_thumbnails_after_initial_load() {
        let dir = scratch("idle-hook");
        let mut app = app_at(&dir);
        let bytes = fixture_png(80, 40);
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(ClipboardEntry::image("img1", 1, ImageExt::Png, None), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("txt1", 2, "fixture"), 10)
                .ok
        );
        app.poll_hook(CaptureClock {
            monotonic_us: 10_000_000,
            epoch_ms: 10_000,
        });
        assert!(app.thumbs.has_thumb("img1"));
        assert_eq!(app.next_deadline_ms(10_000, 10_000), None);
        let reads = app.store.history_read_count();
        let store_stats = app.store.history_stat_count();
        let thumb_stats = app.thumbs.stat_count();
        for step in 1..50 {
            let wall = 10_000 + step * 25;
            app.poll_hook(CaptureClock {
                monotonic_us: wall * 1_000,
                epoch_ms: wall,
            });
        }
        assert_eq!(app.store.history_read_count(), reads);
        assert_eq!(app.store.history_stat_count(), store_stats);
        assert_eq!(app.thumbs.stat_count(), thumb_stats);
        assert_eq!(app.store.all().len(), 2);
        assert_eq!(app.store.history_read_count(), reads);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn coarse_deadline_reloads_history_only_when_file_changes() {
        let dir = scratch("coarse-store");
        let mut app = app_at(&dir);
        assert!(
            app.store
                .append(ClipboardEntry::text("old", 1, "old"), 10)
                .ok
        );
        app.poll_hook(CaptureClock {
            monotonic_us: 10_000_000,
            epoch_ms: 10_000,
        });
        let reads = app.store.history_read_count();
        let stats = app.store.history_stat_count();
        app.poll_hook(CaptureClock {
            monotonic_us: 12_000_000,
            epoch_ms: 12_000,
        });
        assert_eq!(app.store.history_read_count(), reads);
        assert_eq!(app.store.history_stat_count(), stats + 2);
        let replacement =
            ClipboardStore::serialize_history(&[ClipboardEntry::text("fresh", 2, "coarse-change")]);
        std::fs::write(app.store.history_path(), replacement).unwrap();
        app.poll_hook(CaptureClock {
            monotonic_us: 14_000_000,
            epoch_ms: 14_000,
        });
        assert_eq!(app.store.history_read_count(), reads + 1);
        let rows = app.store.all();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "fresh");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn thumbnail_backfill_runs_on_its_deadline_and_exposes_wake() {
        let dir = scratch("backfill-deadline");
        let mut app = app_at(&dir);
        let bytes = fixture_png(80, 40);
        for id in ["img1", "img2"] {
            assert!(app.store.save_image(id, &bytes, ImageExt::Png));
        }
        assert!(
            app.store
                .append(ClipboardEntry::image("img1", 1, ImageExt::Png, None), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::image("img2", 2, ImageExt::Png, None), 10)
                .ok
        );
        app.poll_hook(CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 1_000,
        });
        assert!(app.thumbs.has_thumb("img2"));
        assert!(!app.thumbs.has_thumb("img1"));
        assert_eq!(app.next_deadline_ms(1_000, 1_000), Some(1_100));
        app.poll_hook(CaptureClock {
            monotonic_us: 1_025_000,
            epoch_ms: 1_025,
        });
        assert!(!app.thumbs.has_thumb("img1"));
        assert_eq!(app.next_deadline_ms(1_025, 1_025), Some(1_100));
        app.poll_hook(CaptureClock {
            monotonic_us: 1_100_000,
            epoch_ms: 1_100,
        });
        assert!(app.thumbs.has_thumb("img1"));
        assert_eq!(app.next_deadline_ms(1_100, 1_100), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn capture_store_revalidation_and_respawn_drive_idle_deadlines() {
        let dir = scratch("capture-idle-deadline");
        let mut app = app_at(&dir);
        app.capture_enabled = true;
        app.selection_restore_done = true;
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 1_000,
        };
        let mut live = LiveCapture::new(Deployment::Development);
        live.machine.start(&app.store, clock);
        app.live_capture = Some(live);
        app.poll_hook(clock);
        assert_eq!(app.next_deadline_ms(1_000, 1_000), Some(3_000));
        app.live_capture
            .as_mut()
            .unwrap()
            .machine
            .on_watcher_eof(1_000);
        assert_eq!(app.next_deadline_ms(1_000, 1_000), Some(2_000));
        app.poll_hook(CaptureClock {
            monotonic_us: 2_000_000,
            epoch_ms: 2_000,
        });
        assert_eq!(app.next_deadline_ms(2_000, 2_000), Some(3_000));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_hook_advances_on_due_deadline_only_while_picker_visible() {
        let dir = scratch("gif-deadline");
        let mut app = app_at(&dir);
        assert!(
            app.store
                .save_image("gif1", crate::gif::FIXTURE_GIF, ImageExt::Gif)
        );
        assert!(
            app.store
                .append(ClipboardEntry::image("gif1", 1, ImageExt::Gif, None), 10)
                .ok
        );
        app.picker.show(&app.store);
        app.refresh_gifs(1_000);
        assert_eq!(app.gif_debug()[0]["running"], true);
        assert_eq!(app.gif_debug()[0]["frames"], 1);
        assert_eq!(app.next_deadline_ms(1_000, 1_000), Some(1_100));
        app.poll_hook(CaptureClock {
            monotonic_us: 1_050_000,
            epoch_ms: 1_050,
        });
        assert_eq!(app.gif_debug()[0]["frames"], 1);
        assert_eq!(app.next_deadline_ms(1_050, 1_050), Some(1_100));
        app.poll_hook(CaptureClock {
            monotonic_us: 1_100_000,
            epoch_ms: 1_100,
        });
        assert_eq!(app.gif_debug()[0]["frames"], 2);
        assert_eq!(app.next_deadline_ms(1_100, 1_100), Some(1_250));
        app.picker.hide();
        app.poll_hook(CaptureClock {
            monotonic_us: 1_250_000,
            epoch_ms: 1_250,
        });
        assert_eq!(app.gif_debug()[0]["running"], false);
        assert_eq!(app.gif_debug()[0]["frames"], 2);
        assert_eq!(app.next_deadline_ms(1_250, 1_250), None);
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
        let mut live = LiveCapture::new(Deployment::Development);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        live.machine.start(&app.store, clock);
        live.backend = Box::new(Stub {
            text: Some("fresh text".to_string()),
            ..Default::default()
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
    fn picker_keys_ignore_modifier_events_and_keep_shortcuts() {
        let dir = scratch("picker-modifiers");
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
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let window = tinshell_app::WindowId(1);
        let key = |keysym: Option<u32>, utf8: Option<&str>, pressed: bool| WindowEvent::Key {
            window,
            keycode: 0,
            keysym,
            utf8: utf8.map(str::to_string),
            pressed,
            modifiers: KeyModifiers::default(),
        };
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            let _ = app.handle_window_event(
                &key(Some(keysym), None, true),
                &mut writer,
                &mut preview,
                1_000,
            );
            let _ = app.handle_window_event(
                &key(Some(keysym), None, false),
                &mut writer,
                &mut preview,
                1_000,
            );
        }
        assert!(app.picker.query().is_empty());
        assert!(app.handle_window_event(
            &key(Some(0xff51), None, true),
            &mut writer,
            &mut preview,
            1_000
        ));
        assert!(app.picker.query().is_empty());
        assert!(app.handle_window_event(
            &key(Some(u32::from('a')), Some("a"), true),
            &mut writer,
            &mut preview,
            1_000
        ));
        assert_eq!(app.picker.query(), "a");
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        let ctrl_a = WindowEvent::Key {
            window,
            keycode: 0,
            keysym: Some(u32::from('a')),
            utf8: Some("\u{1}".to_string()),
            pressed: true,
            modifiers: ctrl,
        };
        assert!(app.handle_window_event(&ctrl_a, &mut writer, &mut preview, 1_000));
        assert!(app.handle_window_event(
            &key(Some(0xff08), None, true),
            &mut writer,
            &mut preview,
            1_000
        ));
        assert!(app.picker.query().is_empty());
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
            modifiers: Default::default(),
            serial: None,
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
                modifiers: Default::default(),
                serial: None,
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
                modifiers: Default::default(),
                serial: None,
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
                modifiers: Default::default(),
                serial: None,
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
    fn picker_paintbrush_control_opens_image_in_annotate_only_for_images() {
        let dir = scratch("picker-annotate");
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
                .append(ClipboardEntry::text("t1", 2, "plain text"), 10)
                .ok
        );
        app.set_monitor_size(1280.0, 800.0);
        app.picker.show(&app.store);
        let now = 1_000_000;
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let window = tinshell_app::WindowId(1);
        let layout = app.picker_layout(now);
        let image_row = layout
            .rows
            .iter()
            .find(|row| row.preview_rect.is_some())
            .unwrap()
            .clone();
        let annotate = image_row.annotate_rect.expect("image paintbrush rect");
        assert!(image_row.delete_rect.right() < annotate.x);
        assert!(annotate.right() < image_row.preview_rect.unwrap().x);
        let annotate_x = annotate.x + annotate.width / 2.0;
        let annotate_y = annotate.y + annotate.height / 2.0;
        assert!(app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(BTN_LEFT),
                source: tinshell_app::InputSource::Pointer,
                x: annotate_x,
                y: annotate_y,
                modifiers: Default::default(),
                serial: None,
            },
            &mut writer,
            &mut preview,
            now
        ));
        let expected = app.store.image_path("img1").to_string_lossy().into_owned();
        assert_eq!(
            preview.sent,
            vec![vec!["annotate".to_string(), "open".to_string(), expected]]
        );
        assert_eq!(preview.hides, 1);
        assert!(!app.picker.visible);
        assert!(writer.texts.is_empty());

        app.picker.show(&app.store);
        let layout = app.picker_layout(now);
        let text_row = layout
            .rows
            .iter()
            .find(|row| row.annotate_rect.is_none() && row.preview_rect.is_none())
            .unwrap()
            .clone();
        assert!(app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(BTN_LEFT),
                source: tinshell_app::InputSource::Pointer,
                x: annotate_x,
                y: text_row.rect.y + text_row.rect.height / 2.0,
                modifiers: Default::default(),
                serial: None,
            },
            &mut writer,
            &mut preview,
            now
        ));
        assert_eq!(preview.sent.len(), 1);
        assert_eq!(writer.texts, vec!["plain text".to_string()]);
        assert!(!app.picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn selected_gif_animates_through_the_production_picker_render_path() {
        let dir = scratch("gif-picker");
        let mut app = app_at(&dir);
        assert!(
            app.store
                .save_image("gif1", crate::gif::FIXTURE_GIF, ImageExt::Gif)
        );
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

    #[test]
    fn development_mount_disables_capture_and_ignores_config_enable() {
        let dir = scratch("dev-gate");
        set_capture_config(&dir, true);
        let mut app = app_at(&dir);
        assert!(app.capture_configured);
        assert!(app.capture_isolated);
        assert!(!app.capture_enabled);
        assert_eq!(app.capture_disabled_reason(), Some("development-isolation"));
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        assert_eq!(app.start_capture(clock), 0);
        assert!(app.live_capture.is_none());
        app.poll_capture(clock);
        assert!(!app.capture.is_running());
        assert!(!app.store.history_path().exists());
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        ClipboardApp::attach_service_hooks(&mut service);
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        assert!(service.state.live_capture.is_none());
        assert!(!service.state.capture.is_running());
        assert!(!service.state.store.history_path().exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_config_disable_is_reported_as_config_reason() {
        let dir = scratch("prod-config-off");
        set_capture_config(&dir, false);
        let mut app = production_app_at(&dir);
        assert!(!app.capture_configured);
        assert!(!app.capture_isolated);
        assert!(!app.capture_enabled);
        assert_eq!(app.capture_disabled_reason(), Some("config"));
        assert_eq!(
            app.start_capture(CaptureClock {
                monotonic_us: 0,
                epoch_ms: 1
            }),
            0
        );
        assert!(app.live_capture.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn development_child_probe() {
        let dir = std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_TEST_DIR").unwrap());
        let marker =
            std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_FAKE_MARKER").unwrap());
        set_capture_config(&dir, true);
        let clipboard_dir = dir.join("data/clipboard");
        std::fs::create_dir_all(&clipboard_dir).unwrap();
        let history = clipboard_dir.join("history.jsonl");
        let sentinel = b"{\"id\":\"seed\",\"ts\":1,\"mime\":\"text\",\"text\":\"fixture seed\"}\n";
        std::fs::write(&history, sentinel).unwrap();

        let mut app = app_at(&dir);
        assert!(!app.capture_enabled);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        assert_eq!(app.start_capture(clock), 0);
        assert!(app.live_capture.is_none());
        app.poll_capture(clock);
        assert!(!app.capture.is_running());
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        ClipboardApp::attach_service_hooks(&mut service);
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        assert!(service.state.live_capture.is_none());
        assert!(!service.state.capture.is_running());
        assert_eq!(std::fs::read(&history).unwrap(), sentinel);
        assert!(!clipboard_dir.join("img").exists());
        assert!(!clipboard_dir.join("thumbs").exists());
        assert!(
            !marker.exists(),
            "development capture invoked fake live tools"
        );
    }

    #[test]
    fn development_instance_never_invokes_live_clipboard_tools() {
        if std::env::var("TINSHELL_CLIPBOARD_DEV_CHILD").as_deref() == Ok("1") {
            development_child_probe();
            return;
        }
        let dir = scratch("dev-path");
        write_fake_clipboard_tools(&dir);
        let marker = dir.join("calls.log");
        let (ok, stdout, stderr) = spawn_child_test(
            "app::tests::development_instance_never_invokes_live_clipboard_tools",
            "TINSHELL_CLIPBOARD_DEV_CHILD",
            &dir,
            &marker,
        );
        let marker_exists = marker.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "child failed:\n{stdout}\n{stderr}");
        assert!(
            !marker_exists,
            "development instance invoked live clipboard tools"
        );
    }

    fn picker_activation_press(app: &mut ClipboardApp, entry_id: &str) -> WindowEvent {
        app.set_monitor_size(1280.0, 800.0);
        app.refresh_picker(None);
        app.picker.show(&app.store);
        let index = app
            .picker
            .rows
            .iter()
            .position(|row| row.id == entry_id)
            .expect("entry row is visible");
        let layout = app.picker_layout(1_000_000);
        let row = layout
            .rows
            .iter()
            .find(|row| row.index == index)
            .expect("laid-out row")
            .clone();
        WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::Press(BTN_LEFT),
            source: tinshell_app::InputSource::Pointer,
            x: row.rect.x + row.rect.width / 2.0,
            y: row.rect.y + row.rect.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn development_activation_child_probe() {
        let dir = std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_TEST_DIR").unwrap());
        let marker =
            std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_FAKE_MARKER").unwrap());
        set_capture_config(&dir, true);
        let mut app = app_at(&dir);
        assert!(app.capture_isolated);
        let bytes = fixture_png(16, 16);
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(ClipboardEntry::image("img1", 2, ImageExt::Png, None), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("t1", 3, "fixture-selection"), 10)
                .ok
        );
        let press = picker_activation_press(&mut app, "t1");
        WindowApplication::window_event(&mut app, "picker", &press);
        assert!(
            app.picker.visible,
            "development activation closed the picker"
        );
        let mut writer = app.live_writer();
        assert_eq!(
            writer.copy_text("fixture-selection"),
            Err(ClipboardWriteError::DevelopmentIsolation)
        );
        assert_eq!(
            writer.copy_image(&bytes, ImageExt::Png),
            Err(ClipboardWriteError::DevelopmentIsolation)
        );
        let image = ClipboardEntry::image("img1", 2, ImageExt::Png, None);
        assert!(!app.picker.activate_entry(&image, &app.store, &mut writer));
        assert!(app.picker.visible);
        let mut backend = crate::capture::LiveBackend::new(Deployment::Development);
        backend.claim_text("fixture-selection");
        backend.claim_image(&bytes, ImageExt::Png);
        let registry = app.register_commands();
        let _ = registry.invoke(&mut app, &["clipboard".to_string(), "clear".to_string()]);
        assert!(app.store.all().is_empty());
        assert!(
            !marker.exists(),
            "development activation invoked live tools"
        );
    }

    #[test]
    fn development_activation_never_invokes_live_clipboard_tools() {
        if std::env::var("TINSHELL_CLIPBOARD_DEV_ACT_CHILD").as_deref() == Ok("1") {
            development_activation_child_probe();
            return;
        }
        let dir = scratch("dev-activate");
        write_fake_clipboard_tools(&dir);
        let marker = dir.join("calls.log");
        let (ok, stdout, stderr) = spawn_child_test(
            "app::tests::development_activation_never_invokes_live_clipboard_tools",
            "TINSHELL_CLIPBOARD_DEV_ACT_CHILD",
            &dir,
            &marker,
        );
        let marker_exists = marker.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "child failed:\n{stdout}\n{stderr}");
        assert!(
            !marker_exists,
            "development activation invoked live clipboard tools"
        );
    }

    fn production_activation_child_probe() {
        let dir = std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_TEST_DIR").unwrap());
        let marker =
            std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_FAKE_MARKER").unwrap());
        let mut app = production_app_at(&dir);
        let bytes = fixture_png(16, 16);
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(ClipboardEntry::image("img1", 2, ImageExt::Png, None), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("t1", 3, "fixture-selection"), 10)
                .ok
        );
        let press = picker_activation_press(&mut app, "t1");
        WindowApplication::window_event(&mut app, "picker", &press);
        assert!(
            !app.picker.visible,
            "production activation kept picker open"
        );
        let calls = std::fs::read_to_string(&marker).unwrap();
        assert!(calls.contains("wl-copy"), "production copy missed: {calls}");
        let mut writer = app.live_writer();
        assert_eq!(writer.copy_image(&bytes, ImageExt::Png), Ok(()));
        let calls = std::fs::read_to_string(&marker).unwrap();
        assert!(calls.contains("wl-copy --type image/png"));
        assert!(!calls.contains("fixture-selection"));
    }

    #[test]
    fn clipboard_app_captures_and_activates_file_list_entries() {
        let dir = scratch("files-entry");
        let mut app = app_at(&dir);
        app.capture_enabled = false;
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        let paths = vec!["/tmp/a b".to_string(), "/tmp/c".to_string()];
        app.capture.start(&app.store, clock);
        let mut stub = Stub {
            types: vec!["text/uri-list".to_string()],
            files: Some(paths.clone()),
            ..Default::default()
        };
        let outcome = app.probe_capture(&mut stub, clock, "files1");
        assert!(matches!(outcome, CaptureOutcome::Captured { .. }));
        assert_eq!(stub.claimed_files, vec![paths.clone()]);
        app.refresh_picker(None);
        app.picker.show(&app.store);
        assert_eq!(app.picker.rows.len(), 1);
        assert_eq!(app.picker.rows[0].mime, crate::store::EntryMime::Files);
        assert!(app.render_picker_frame_at(1.0, 1_000).unwrap().width() > 0);
        let entry = app.picker.rows[0].clone();
        let mut writer = StubWriter::default();
        assert!(app.picker.activate_entry(&entry, &app.store, &mut writer));
        assert_eq!(writer.files, vec![paths]);
        assert!(!app.picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_activation_uses_live_writer_with_fake_tools() {
        if std::env::var("TINSHELL_CLIPBOARD_PROD_ACT_CHILD").as_deref() == Ok("1") {
            production_activation_child_probe();
            return;
        }
        let dir = scratch("prod-activate");
        write_fake_clipboard_tools(&dir);
        let marker = dir.join("calls.log");
        let (ok, stdout, stderr) = spawn_child_test(
            "app::tests::production_activation_uses_live_writer_with_fake_tools",
            "TINSHELL_CLIPBOARD_PROD_ACT_CHILD",
            &dir,
            &marker,
        );
        let marker_exists = marker.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "child failed:\n{stdout}\n{stderr}");
        assert!(
            marker_exists,
            "production activation did not invoke fake wl-copy"
        );
    }

    fn production_child_probe() {
        let dir = std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_TEST_DIR").unwrap());
        let marker =
            std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_FAKE_MARKER").unwrap());
        set_capture_config(&dir, true);
        let mut app = production_app_at(&dir);
        assert!(app.capture_enabled);
        assert_eq!(app.capture_disabled_reason(), None);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        assert_eq!(app.start_capture(clock), 0);
        let mut captured = false;
        for _ in 0..150 {
            app.poll_capture(CaptureClock::now());
            if !app.store.all().is_empty() {
                captured = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(captured, "fake live selection was not captured");
        let rows = app.store.all();
        assert_eq!(rows[0].text.as_deref(), Some("fake live selection"));
        let calls = std::fs::read_to_string(&marker).unwrap();
        assert!(calls.contains("wl-paste"));
        assert!(calls.contains("wl-copy"));
        drop(app);
    }

    fn production_capture_wake_child_probe() {
        let dir = std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_TEST_DIR").unwrap());
        let _marker =
            std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_FAKE_MARKER").unwrap());
        let delayed = r#"#!/bin/sh
printf 'wl-paste %s\n' "$*" >> "$TINSHELL_CLIPBOARD_FAKE_MARKER"
case "$1" in
  --watch)
    sleep 0.2
    printf 'changed\n'
    exec sleep 5
    ;;
  --list-types)
    printf 'text/plain\n'
    ;;
  --type)
    ;;
  *)
    printf 'fake live selection\n'
    ;;
esac
"#;
        std::fs::write(dir.join("fake-bin/wl-paste"), delayed).unwrap();
        set_capture_config(&dir, true);
        let mut app = production_app_at(&dir);
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        ClipboardApp::attach_service_hooks(&mut service);
        let control = service.runtime.control();
        service.state.attach_wake_notifier(control.notifier());
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        let started = std::time::Instant::now();
        let _ = service
            .poll(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "watcher line took {:?}",
            started.elapsed()
        );
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        let rows = service.state.store.all();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text.as_deref(), Some("fake live selection"));
    }

    #[test]
    fn production_capture_wakes_host_for_watcher_line() {
        if std::env::var("TINSHELL_CLIPBOARD_WAKE_CHILD").as_deref() == Ok("1") {
            production_capture_wake_child_probe();
            return;
        }
        let dir = scratch("prod-wake");
        write_fake_clipboard_tools(&dir);
        let marker = dir.join("calls.log");
        let (ok, stdout, stderr) = spawn_child_test(
            "app::tests::production_capture_wakes_host_for_watcher_line",
            "TINSHELL_CLIPBOARD_WAKE_CHILD",
            &dir,
            &marker,
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "child failed:\n{stdout}\n{stderr}");
    }

    #[test]
    fn production_instance_capture_with_fake_tools_writes_history() {
        if std::env::var("TINSHELL_CLIPBOARD_PROD_CHILD").as_deref() == Ok("1") {
            production_child_probe();
            return;
        }
        let dir = scratch("prod-path");
        write_fake_clipboard_tools(&dir);
        let marker = dir.join("calls.log");
        let (ok, stdout, stderr) = spawn_child_test(
            "app::tests::production_instance_capture_with_fake_tools_writes_history",
            "TINSHELL_CLIPBOARD_PROD_CHILD",
            &dir,
            &marker,
        );
        let marker_exists = marker.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "child failed:\n{stdout}\n{stderr}");
        assert!(
            marker_exists,
            "production capture did not invoke fake tools"
        );
    }

    fn seed_restore_history(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let clipboard_dir = dir.join("data/clipboard");
        std::fs::create_dir_all(&clipboard_dir).unwrap();
        let history = clipboard_dir.join("history.jsonl");
        let pinned = clipboard_dir.join("pinned.json");
        let legacy = "{\"id\":\"old\",\"ts\":100,\"mime\":\"text\",\"text\":\"older\"}\n";
        let newer = "{\"id\":\"new\",\"ts\":200,\"mime\":\"text\",\"text\":\"newest\"}\n";
        std::fs::write(&history, format!("{legacy}{newer}")).unwrap();
        std::fs::write(&pinned, "[\"old\"]").unwrap();
        (history, pinned)
    }

    #[test]
    fn production_restore_selection_claims_newest_once_and_preserves_history() {
        let dir = scratch("restore-once");
        let (history, pinned) = seed_restore_history(&dir);
        let history_before = std::fs::read(&history).unwrap();
        let pinned_before = std::fs::read(&pinned).unwrap();
        let mut app = production_app_at(&dir);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        let mut stub = Stub {
            text: Some("newest".to_string()),
            ..Default::default()
        };
        assert_eq!(
            app.restore_selection(&mut stub, clock),
            RestoreOutcome::RestoredText {
                id: "new".to_string()
            }
        );
        assert_eq!(stub.claimed_text, vec!["newest"]);
        assert_eq!(
            app.restore_selection(&mut stub, clock),
            RestoreOutcome::AlreadyDone
        );
        assert_eq!(stub.claimed_text, vec!["newest"]);
        assert_eq!(std::fs::read(&history).unwrap(), history_before);
        assert_eq!(std::fs::read(&pinned).unwrap(), pinned_before);
        assert_eq!(app.store.all().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picker_open_selection_render_and_preview_bound_generated_giant_history() {
        use crate::store::{TEXT_PREVIEW_MAX_CHARS, TEXT_PREVIEW_MAX_LINES};
        use std::time::Instant;
        let dir = scratch("picker-giant");
        let clipboard_dir = dir.join("data/clipboard");
        let img_dir = clipboard_dir.join("img");
        std::fs::create_dir_all(&img_dir).unwrap();
        let png = fixture_png(80, 40);
        std::fs::write(img_dir.join("img1.png"), &png).unwrap();
        let giant = format!(
            "PICKER-GIANT-prefix\nsecond line\nthird line\nfourth line\nfifth line\n{}",
            "P".repeat(12 * 1024 * 1024)
        );
        let entries = [
            ClipboardEntry::text("giant", 300, &giant),
            ClipboardEntry::text("small", 200, "small visible"),
            ClipboardEntry::image(
                "img1",
                100,
                ImageExt::Png,
                Some(crate::store::content_hash(&png)),
            ),
        ];
        let history = clipboard_dir.join("history.jsonl");
        std::fs::write(&history, ClipboardStore::serialize_history(&entries)).unwrap();

        let mut app = app_at(&dir);
        app.capture_enabled = false;
        let started = Instant::now();
        app.picker.show(&app.store);
        assert!(app.picker.visible);
        assert_eq!(app.store.history_load_count(), 0);
        assert!(!app.store.history_loaded());
        assert_eq!(
            app.picker
                .rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["giant", "small", "img1"]
        );
        let giant_row = &app.picker.rows[0];
        assert!(giant_row.text_truncated);
        let preview = giant_row.text.as_deref().unwrap();
        assert!(preview.starts_with("PICKER-GIANT-prefix"));
        assert!(preview.chars().count() <= TEXT_PREVIEW_MAX_CHARS);
        assert!(preview.lines().count() <= TEXT_PREVIEW_MAX_LINES);
        assert_eq!(app.store.payload_size(giant_row), giant.len() as u64);
        assert_eq!(app.picker.rows[1].text.as_deref(), Some("small visible"));
        assert_eq!(
            app.picker.rows[2].image_path.as_deref(),
            Some("img/img1.png")
        );

        let mut writer = StubWriter::default();
        let giant_row = giant_row.clone();
        assert!(
            !app.picker
                .activate_entry(&giant_row, &app.store, &mut writer)
        );
        assert!(writer.texts.is_empty());
        assert!(app.picker.visible);

        app.picker.move_selection(1);
        assert_eq!(app.picker.selected_id.as_deref(), Some("small"));
        app.picker.move_selection(1);
        assert_eq!(app.picker.selected_id.as_deref(), Some("img1"));

        let layout = app.picker_layout(1_000);
        assert_eq!(layout.rows.len(), 3);
        let surface = app.render_picker_frame_at(1.0, 1_000).unwrap();
        assert!(surface.width() > 0 && surface.height() > 0);
        assert!(started.elapsed().as_secs_f64() < 5.0);
        assert_eq!(app.store.history_load_count(), 0);

        let mut preview_host = StubPreviewHost::default();
        app.picker.select_row(2);
        let tokens = app
            .picker
            .preview_row(&app.store, 2, &mut preview_host)
            .unwrap();
        assert_eq!(tokens[0], "media");
        assert!(tokens[2].ends_with("img/img1.png"));
        assert_eq!(preview_host.hides, 1);
        assert_eq!(app.store.history_load_count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_restore_selection_with_large_history_avoids_full_load_and_rewrite() {
        use std::os::unix::fs::MetadataExt;
        let dir = scratch("restore-large-app");
        let clipboard_dir = dir.join("data/clipboard");
        std::fs::create_dir_all(&clipboard_dir).unwrap();
        let history = clipboard_dir.join("history.jsonl");
        let giant = "L".repeat(10 * 1024 * 1024 + 11);
        let entries = [
            ClipboardEntry::text("giant", 100, &giant),
            ClipboardEntry::text("new", 200, "newest"),
        ];
        std::fs::write(&history, ClipboardStore::serialize_history(&entries)).unwrap();
        let inode = std::fs::metadata(&history).unwrap().ino();
        let before_len = std::fs::metadata(&history).unwrap().len();
        let mut app = production_app_at(&dir);
        app.capture_enabled = false;
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        let mut stub = Stub {
            text: Some("newest".to_string()),
            ..Default::default()
        };
        assert_eq!(
            app.restore_selection(&mut stub, clock),
            RestoreOutcome::RestoredText {
                id: "new".to_string()
            }
        );
        assert_eq!(stub.claimed_text, vec!["newest"]);
        assert_eq!(app.store.history_load_count(), 0);
        assert_eq!(app.store.meta_read_count(), 1);
        assert!(!app.store.history_loaded());
        assert_eq!(std::fs::metadata(&history).unwrap().ino(), inode);
        assert_eq!(std::fs::metadata(&history).unwrap().len(), before_len);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn development_poll_hook_with_large_history_keeps_payloads_unloaded() {
        use std::os::unix::fs::MetadataExt;
        let dir = scratch("startup-large-hook");
        let clipboard_dir = dir.join("data/clipboard");
        std::fs::create_dir_all(&clipboard_dir).unwrap();
        let history = clipboard_dir.join("history.jsonl");
        let giant = "M".repeat(10 * 1024 * 1024 + 3);
        let entries = [
            ClipboardEntry::text("new", 200, "newest"),
            ClipboardEntry::text("giant", 100, &giant),
        ];
        std::fs::write(&history, ClipboardStore::serialize_history(&entries)).unwrap();
        let inode = std::fs::metadata(&history).unwrap().ino();
        let mut app = app_at(&dir);
        let clock = CaptureClock {
            monotonic_us: 10_000_000,
            epoch_ms: 10_000,
        };
        app.poll_hook(clock);
        assert_eq!(app.store.history_load_count(), 0);
        assert!(!app.store.history_loaded());
        assert_eq!(std::fs::metadata(&history).unwrap().ino(), inode);
        assert!(!app.thumbs.has_pending_backfill());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn development_restore_selection_is_disabled_without_tools() {
        let dir = scratch("restore-dev");
        let (history, pinned) = seed_restore_history(&dir);
        let history_before = std::fs::read(&history).unwrap();
        let pinned_before = std::fs::read(&pinned).unwrap();
        let mut app = app_at(&dir);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        app.poll_hook(clock);
        let mut stub = Stub {
            text: Some("newest".to_string()),
            ..Default::default()
        };
        assert_eq!(
            app.restore_selection(&mut stub, clock),
            RestoreOutcome::AlreadyDone
        );
        assert!(stub.claimed_text.is_empty());
        assert_eq!(std::fs::read(&history).unwrap(), history_before);
        assert_eq!(std::fs::read(&pinned).unwrap(), pinned_before);
        assert!(app.live_capture.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn development_restore_selection_returns_disabled_before_startup_hook() {
        let dir = scratch("restore-dev-direct");
        let (history, _) = seed_restore_history(&dir);
        let history_before = std::fs::read(&history).unwrap();
        let mut app = app_at(&dir);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        let mut stub = Stub {
            text: Some("newest".to_string()),
            ..Default::default()
        };
        assert_eq!(
            app.restore_selection(&mut stub, clock),
            RestoreOutcome::Disabled
        );
        assert!(stub.claimed_text.is_empty());
        assert_eq!(std::fs::read(&history).unwrap(), history_before);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn production_startup_restore_child_probe() {
        let dir = std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_TEST_DIR").unwrap());
        let marker =
            std::path::PathBuf::from(std::env::var("TINSHELL_CLIPBOARD_FAKE_MARKER").unwrap());
        set_capture_config(&dir, false);
        let (history, pinned) = seed_restore_history(&dir);
        let history_before = std::fs::read(&history).unwrap();
        let pinned_before = std::fs::read(&pinned).unwrap();
        let mut app = production_app_at(&dir);
        assert!(!app.capture_enabled);
        assert!(!app.capture_isolated);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        app.poll_hook(clock);
        let calls = std::fs::read_to_string(&marker).unwrap();
        assert!(calls.contains("wl-copy"), "startup restore missed: {calls}");
        assert_eq!(
            calls.lines().count(),
            1,
            "restore ran more than once: {calls}"
        );
        assert_eq!(std::fs::read(&history).unwrap(), history_before);
        assert_eq!(std::fs::read(&pinned).unwrap(), pinned_before);
        app.poll_hook(CaptureClock {
            monotonic_us: 2_000_000,
            epoch_ms: 3_000,
        });
        let calls_after = std::fs::read_to_string(&marker).unwrap();
        assert_eq!(calls_after, calls);
    }

    #[test]
    fn production_startup_hook_restores_selection_with_fake_tools() {
        if std::env::var("TINSHELL_CLIPBOARD_PROD_RESTORE_CHILD").as_deref() == Ok("1") {
            production_startup_restore_child_probe();
            return;
        }
        let dir = scratch("prod-restore");
        write_fake_clipboard_tools(&dir);
        let marker = dir.join("calls.log");
        let (ok, stdout, stderr) = spawn_child_test(
            "app::tests::production_startup_hook_restores_selection_with_fake_tools",
            "TINSHELL_CLIPBOARD_PROD_RESTORE_CHILD",
            &dir,
            &marker,
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "child failed:\n{stdout}\n{stderr}");
    }

    #[test]
    fn output_event_updates_picker_monitor_geometry_from_logical_output_size() {
        let dir = scratch("output-size");
        let mut app = app_at(&dir);
        for index in 0..24 {
            let id = format!("t{index}");
            assert!(
                app.store
                    .append(
                        ClipboardEntry::text(&id, 10 + index, format!("entry {index}")),
                        100
                    )
                    .ok
            );
        }
        assert_eq!(app.picker_layout(1_000).card.width, 652.0);
        let event = tinshell_app::OutputEvent {
            output: tinshell_app::OutputInfo {
                mode_width: 2000,
                mode_height: 1000,
                scale: 2,
                ..Default::default()
            },
            ..Default::default()
        };
        WindowApplication::output_event(&mut app, &event);
        assert_eq!((app.monitor_width, app.monitor_height), (1000.0, 500.0));
        let layout = app.picker_layout(1_000);
        assert_eq!(layout.card.width, 512.0);
        assert_eq!(layout.card.height, 496.0);
        let rendered = app.render_picker_frame_at(1.0, 1_000).unwrap();
        assert_eq!((rendered.width(), rendered.height()), (512, 496));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn scrollable_picker_app(name: &str, rows: usize) -> (std::path::PathBuf, ClipboardApp) {
        let dir = scratch(name);
        let mut app = app_at(&dir);
        app.capture_enabled = false;
        for index in 0..rows {
            let id = format!("t{index}");
            assert!(
                app.store
                    .append(
                        ClipboardEntry::text(&id, 100 + index as i64, format!("row {index}")),
                        100
                    )
                    .ok
            );
        }
        app.set_monitor_size(900.0, 180.0);
        app.picker.show(&app.store);
        app.render_picker_frame_at(1.0, 1_000).unwrap();
        (dir, app)
    }

    fn scrollbar_zone_point(layout: &PickerLayout) -> (f64, f64) {
        (
            layout.rows_viewport.right() - 1.0,
            layout.rows_viewport.y + layout.rows_viewport.height / 2.0,
        )
    }

    #[test]
    fn picker_scrollbar_thumb_drag_track_click_clamps_and_blocks_row_activation() {
        let (dir, mut app) = scrollable_picker_app("scrollbar-drag", 20);
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let now = 1_000;
        let layout = app.picker_layout(now);
        assert!(layout.scroll.max_offset() > 0.0);
        assert!(layout.scrollbar.is_none());
        let (hover_x, hover_y) = scrollbar_zone_point(&layout);
        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            hover_x,
            hover_y,
            &mut writer,
            &mut preview,
            now + 10
        ));
        assert!(app.picker.scrollbar.opacity() > 0.99);
        assert_eq!(
            app.pointer_cursor("picker", hover_x, hover_y),
            tinshell_ui::CursorRole::Grab
        );
        let layout = app.picker_layout(now + 10);
        let bar = layout.scrollbar.expect("hovered scrollbar is visible");
        assert_eq!(bar.width, 2.0);
        assert_eq!(bar.track.right(), layout.rows_viewport.right());
        let thumb = bar.thumb;
        let grab_x = thumb.x + thumb.width / 2.0;
        let grab_y = thumb.y + thumb.height / 2.0;
        assert!(app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            grab_x,
            grab_y,
            &mut writer,
            &mut preview,
            now + 20
        ));
        assert!(app.picker_scrollbar_drag.is_some());
        assert!(writer.texts.is_empty());
        assert!(app.picker.visible);
        assert_eq!(
            app.pointer_cursor("picker", grab_x, grab_y),
            tinshell_ui::CursorRole::Grabbing
        );

        let target_y = grab_y + layout.rows_viewport.height * 0.5;
        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            grab_x,
            target_y,
            &mut writer,
            &mut preview,
            now + 30
        ));
        let mid = app.picker.scroll.offset;
        assert!(mid > 0.0 && mid < layout.scroll.max_offset());
        assert!(writer.texts.is_empty());

        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            grab_x,
            layout.rows_viewport.bottom() + 200.0,
            &mut writer,
            &mut preview,
            now + 40
        ));
        assert_eq!(app.picker.scroll.offset, layout.scroll.max_offset());
        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            grab_x,
            -200.0,
            &mut writer,
            &mut preview,
            now + 50
        ));
        assert_eq!(app.picker.scroll.offset, 0.0);
        assert!(app.handle_picker_pointer(
            PointerKind::Release(BTN_LEFT),
            grab_x,
            0.0,
            &mut writer,
            &mut preview,
            now + 60
        ));
        assert!(app.picker_scrollbar_drag.is_none());
        assert!(writer.texts.is_empty());
        assert!(app.picker.visible);

        let layout = app.picker_layout(now + 70);
        let bar = layout.scrollbar.expect("scrollbar remains active");
        let track_x = bar.track.x + bar.track.width / 2.0;
        let bottom_y = layout.rows_viewport.bottom() - 1.0;
        assert!(app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            track_x,
            bottom_y,
            &mut writer,
            &mut preview,
            now + 70
        ));
        let after_bottom = app.picker.scroll.offset;
        assert!(after_bottom > layout.scroll.max_offset() * 0.5);
        assert!(after_bottom <= layout.scroll.max_offset());
        assert!(writer.texts.is_empty());
        assert!(app.handle_picker_pointer(
            PointerKind::Release(BTN_LEFT),
            track_x,
            bottom_y,
            &mut writer,
            &mut preview,
            now + 80
        ));

        let layout = app.picker_layout(now + 90);
        let top_y = layout.rows_viewport.y + 1.0;
        assert!(app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            track_x,
            top_y,
            &mut writer,
            &mut preview,
            now + 90
        ));
        assert_eq!(app.picker.scroll.offset, 0.0);
        assert!(writer.texts.is_empty());
        assert!(app.handle_picker_pointer(
            PointerKind::Release(BTN_LEFT),
            track_x,
            top_y,
            &mut writer,
            &mut preview,
            now + 100
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picker_row_clicks_and_wheel_remain_unchanged_while_scrollbar_is_visible() {
        let (dir, mut app) = scrollable_picker_app("scrollbar-rows", 20);
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let now = 1_000;
        let layout = app.picker_layout(now);
        let max_offset = layout.scroll.max_offset();
        assert!(app.handle_picker_pointer(
            PointerKind::Axis { dx: 0.0, dy: 60.0 },
            layout.rows_viewport.x + 20.0,
            layout.rows_viewport.y + 20.0,
            &mut writer,
            &mut preview,
            now + 10
        ));
        assert!(app.picker.scroll.offset > 0.0);
        assert!(app.picker.scrollbar.opacity() > 0.99);
        assert!(app.handle_picker_pointer(
            PointerKind::Axis {
                dx: 0.0,
                dy: 5_000.0
            },
            layout.rows_viewport.x + 20.0,
            layout.rows_viewport.y + 20.0,
            &mut writer,
            &mut preview,
            now + 20
        ));
        assert_eq!(app.picker.scroll.offset, max_offset);
        assert!(app.handle_picker_pointer(
            PointerKind::Axis {
                dx: 0.0,
                dy: -5_000.0
            },
            layout.rows_viewport.x + 20.0,
            layout.rows_viewport.y + 20.0,
            &mut writer,
            &mut preview,
            now + 30
        ));
        assert_eq!(app.picker.scroll.offset, 0.0);

        let layout = app.picker_layout(now + 40);
        let bar = layout.scrollbar.expect("wheel activity shows scrollbar");
        let row = layout.rows.iter().find(|row| row.visible).unwrap();
        let row_x = row.rect.x + row.rect.width * 0.4;
        let row_y = row.rect.y + row.rect.height / 2.0;
        assert!(row_x < bar.track.x - crate::picker::PICKER_SCROLLBAR_HIT_WIDTH);
        assert!(app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            row_x,
            row_y,
            &mut writer,
            &mut preview,
            now + 40
        ));
        assert_eq!(writer.texts.len(), 1);
        assert!(writer.texts[0].starts_with("row "));
        assert!(!app.picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picker_scrollbar_hover_retract_deadlines_and_fit_hidden_state() {
        let (dir, mut app) = scrollable_picker_app("scrollbar-retract", 20);
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let now = 1_000;
        let layout = app.picker_layout(now);
        let (hover_x, hover_y) = scrollbar_zone_point(&layout);
        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            hover_x,
            hover_y,
            &mut writer,
            &mut preview,
            now
        ));
        assert!(app.picker.scrollbar.opacity() > 0.99);
        assert!(app.picker_layout(now).scrollbar.is_some());

        let row = layout.rows.iter().find(|row| row.visible).unwrap();
        let row_x = row.rect.x + row.rect.width * 0.4;
        let row_y = row.rect.y + row.rect.height / 2.0;
        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            row_x,
            row_y,
            &mut writer,
            &mut preview,
            now + 100
        ));
        assert!(app.picker.scrollbar.retract_at_ms().is_some());
        let deadline = app.picker.scrollbar_deadline_ms(now + 100, 60.0);
        assert!(deadline.is_some());
        assert!(app.next_deadline_ms(10_000, now + 100).is_some());
        app.picker.tick_scrollbar(now + 1_100);
        app.picker.tick_scrollbar(now + 1_500);
        assert!(app.picker.scrollbar.opacity() <= 0.01);
        assert!(app.picker_layout(now + 1_500).scrollbar.is_none());
        let _ = std::fs::remove_dir_all(dir);

        let fit_dir = scratch("scrollbar-fit");
        let mut fit = app_at(&fit_dir);
        fit.capture_enabled = false;
        assert!(
            fit.store
                .append(ClipboardEntry::text("a", 1, "one"), 100)
                .ok
        );
        assert!(
            fit.store
                .append(ClipboardEntry::text("b", 2, "two"), 100)
                .ok
        );
        fit.set_monitor_size(900.0, 600.0);
        fit.picker.show(&fit.store);
        fit.render_picker_frame_at(1.0, 1_000).unwrap();
        let layout = fit.picker_layout(1_000);
        assert_eq!(layout.scroll.max_offset(), 0.0);
        assert!(layout.scrollbar.is_none());
        let (x, y) = scrollbar_zone_point(&layout);
        assert!(
            fit.picker
                .scrollbar
                .hit_test(
                    layout.rows_viewport,
                    &layout.scroll,
                    tinshell_draw::Point::new(x, y)
                )
                .is_none()
        );
        assert_eq!(
            fit.pointer_cursor("picker", x, y),
            tinshell_ui::CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(fit_dir);
    }

    #[test]
    fn picker_scrollbar_geometry_tracks_narrow_width_and_window_resize() {
        let (dir, mut app) = scrollable_picker_app("scrollbar-resize", 30);
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let now = 1_000;
        let layout = app.picker_layout(now);
        let (hover_x, hover_y) = scrollbar_zone_point(&layout);
        assert!(app.handle_picker_pointer(
            PointerKind::Motion,
            hover_x,
            hover_y,
            &mut writer,
            &mut preview,
            now
        ));
        let wide = app.picker_layout(now);
        let wide_bar = wide.scrollbar.expect("wide scrollbar visible");
        assert_eq!(wide.card.width, 462.0);
        assert_eq!(wide_bar.track.x, wide.rows_viewport.right() - 2.0);
        assert_eq!(wide_bar.track.right(), wide.rows_viewport.right());
        assert_eq!(wide_bar.width, 2.0);

        app.set_monitor_size(320.0, 180.0);
        let narrow = app.picker_layout(now + 10);
        let narrow_bar = narrow.scrollbar.expect("narrow scrollbar visible");
        assert_eq!(narrow.card.width, 212.0);
        assert!(narrow.card.width < wide.card.width);
        assert_eq!(narrow_bar.track.x, narrow.rows_viewport.right() - 2.0);
        assert_eq!(narrow_bar.track.right(), narrow.rows_viewport.right());
        assert!(narrow_bar.track.x < wide_bar.track.x);
        assert!(narrow_bar.thumb.x >= narrow.rows_viewport.x);
        assert!(narrow_bar.thumb.right() <= narrow.rows_viewport.right());

        let max_before = narrow.scroll.max_offset();
        app.picker.scroll.scroll_to(max_before);
        app.set_monitor_size(320.0, 600.0);
        let tall = app.render_picker_frame_at(1.0, now + 20).unwrap();
        let resized = app.picker_layout(now + 20);
        let resized_max = resized.scroll.max_offset();
        assert!(resized_max < max_before);
        assert!(app.picker.scroll.offset <= resized_max);
        assert_eq!(app.picker.scroll.offset, resized.scroll.offset);
        assert_eq!(tall.width(), resized.card.width.round() as i32);
        let resized_bar = resized.scrollbar.expect("resized scrollbar visible");
        assert!(resized_bar.track.right() <= resized.rows_viewport.right());
        assert!(resized_bar.thumb.bottom() <= resized.rows_viewport.bottom() + 0.001);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_entry_click_places_caret_and_drag_selects_query() {
        let dir = scratch("search-click");
        let mut app = app_at(&dir);
        app.set_monitor_size(1280.0, 800.0);
        app.picker.visible = true;
        app.picker.search_focused = true;
        app.picker.input.set_text("alpha beta");
        let now = 1_000;
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let style = ClipboardStyle::from_config(&app.config);
        let layout = app.picker_layout(now);
        let field = crate::picker::entry_field_rect(&layout);
        let y = field.y + field.height / 2.0;
        for target in [0usize, 4, app.picker.input.char_count()] {
            app.picker.input.set_cursor(target);
            let caret = crate::picker::entry_caret_x(&app.picker.input, &style, &layout, target);
            let x = if target == 0 {
                (caret + 0.5).max(field.x + 0.5)
            } else if caret + 0.5 < field.right() {
                caret + 0.5
            } else {
                caret - 0.5
            };
            assert!(app.handle_picker_pointer(
                PointerKind::Press(BTN_LEFT),
                x,
                y,
                &mut writer,
                &mut preview,
                now
            ));
            assert_eq!(app.picker.input.cursor(), target);
            assert!(app.picker.input.selection().is_none());
            app.handle_picker_pointer(
                PointerKind::Release(BTN_LEFT),
                x,
                y,
                &mut writer,
                &mut preview,
                now,
            );
        }
        app.picker.input.set_cursor(0);
        let start = crate::picker::entry_caret_x(&app.picker.input, &style, &layout, 1) + 0.5;
        let end = crate::picker::entry_caret_x(&app.picker.input, &style, &layout, 6) + 0.5;
        app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            start,
            y,
            &mut writer,
            &mut preview,
            now,
        );
        app.handle_picker_pointer(PointerKind::Motion, end, y, &mut writer, &mut preview, now);
        assert_eq!(app.picker.input.selection(), Some((1, 6)));
        app.handle_picker_pointer(
            PointerKind::Release(BTN_LEFT),
            end,
            y,
            &mut writer,
            &mut preview,
            now,
        );
        let long = "a very long clipboard search query that scrolls the entry past its viewport";
        app.picker.input.set_text(long);
        app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            field.right() - 0.5,
            y,
            &mut writer,
            &mut preview,
            now,
        );
        assert_eq!(app.picker.input.cursor(), app.picker.input.char_count());
        let layout = app.picker_layout(now);
        let entry = layout.entry_rect;
        assert_eq!(
            app.pointer_cursor(
                "picker",
                entry.x + entry.width / 2.0,
                entry.y + entry.height / 2.0
            ),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            app.pointer_cursor("picker", 1.0, layout.card.height - 1.0),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            app.pointer_cursor(
                "other",
                entry.x + entry.width / 2.0,
                entry.y + entry.height / 2.0
            ),
            tinshell_ui::CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_fractional_drag_tracks_raw_deltas_and_coasts_monotonically() {
        let (dir, mut app) = scrollable_picker_app("picker-flick-timeline", 40);
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let layout = app.picker_layout(1_000);
        assert!(layout.scroll.max_offset() > 100.0);
        let x = layout.rows_viewport.x + 20.0;
        let y = layout.rows_viewport.y + 20.0;
        let frame_delta = 2.5;
        let mut raw = 0.0;
        let mut timestamp = 1_000u64;
        for _ in 0..10 {
            assert!(app.handle_picker_pointer(
                PointerKind::ScrollAxis {
                    dx: 0.0,
                    dy: frame_delta,
                    source: AxisSource::Finger,
                    stop: false,
                    timestamp_ms: timestamp,
                },
                x,
                y,
                &mut writer,
                &mut preview,
                1_000 + timestamp as i64,
            ));
            raw += frame_delta;
            assert!(
                (app.picker.scroll.offset - raw).abs() < 1e-9,
                "picker drag {} != raw {raw}",
                app.picker.scroll.offset
            );
            timestamp += 16;
        }
        let release = timestamp + 8;
        let _ = app.handle_picker_pointer(
            PointerKind::ScrollAxis {
                dx: 0.0,
                dy: 0.0,
                source: AxisSource::Finger,
                stop: true,
                timestamp_ms: release,
            },
            x,
            y,
            &mut writer,
            &mut preview,
            1_000 + release as i64,
        );
        let at_lift = app.picker.scroll.offset;
        assert!((at_lift - raw).abs() < 1e-9, "stop frame moved picker");
        let mut steps = Vec::new();
        let mut now = release;
        let mut previous = at_lift;
        while app.picker.flick.is_active() && steps.len() <= 300 {
            let Some(deadline) = app.picker.flick_deadline_ms(now, 60.0) else {
                break;
            };
            if deadline <= now {
                break;
            }
            now = deadline;
            app.advance_flick(now, 1_000_000 + now as i64);
            let offset = app.picker.scroll.offset;
            steps.push(offset - previous);
            previous = offset;
        }
        assert!(steps.len() > 4, "picker coast too fast: {steps:?}");
        let per_frame = (frame_delta / 16.0) * (1000.0 / 60.0);
        assert!(steps[0] > 0.0 && steps[0] <= per_frame + 1e-6);
        for pair in steps.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-9,
                "picker coast accelerated: {pair:?}"
            );
        }
        assert!(!app.picker.flick.is_active());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_flick_glides_picker_and_wheel_press_and_key_cancel() {
        let (dir, mut app) = scrollable_picker_app("picker-flick", 40);
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let layout = app.picker_layout(1_000);
        let max_offset = layout.scroll.max_offset();
        assert!(max_offset > 100.0);
        let x = layout.rows_viewport.x + 20.0;
        let y = layout.rows_viewport.y + 20.0;
        let start_glide = |app: &mut ClipboardApp,
                           writer: &mut StubWriter,
                           preview: &mut StubPreviewHost,
                           base: u64| {
            for (offset, stop) in [(0, false), (16, false), (32, true)] {
                app.handle_picker_pointer(
                    PointerKind::ScrollAxis {
                        dx: 0.0,
                        dy: if stop { 0.0 } else { 50.0 },
                        source: AxisSource::Finger,
                        stop,
                        timestamp_ms: base + offset,
                    },
                    x,
                    y,
                    writer,
                    preview,
                    1_000 + base as i64,
                );
            }
        };
        start_glide(&mut app, &mut writer, &mut preview, 100);
        let immediate = app.picker.scroll.offset;
        assert!(immediate > 0.0, "immediate offset {immediate}");
        assert!(app.next_deadline_ms(132, 1_000_132).is_some());
        assert!(app.advance_flick(149, 1_000_149));
        let mut now = 149;
        let mut frames = 0;
        while app.picker.flick.is_active() && frames < 300 {
            let Some(due) = app.picker.flick_deadline_ms(now, 60.0) else {
                break;
            };
            if due <= now {
                break;
            }
            now = due;
            app.advance_flick(now, 1_000_000 + now as i64);
            frames += 1;
        }
        assert!(!app.picker.flick.is_active());
        let glided = app.picker.scroll.offset;
        assert!(glided > immediate, "flick glided {glided} from {immediate}");
        assert!(glided <= max_offset + 1e-6);
        assert_eq!(app.picker.flick_deadline_ms(now, 60.0), None);

        app.picker.scroll.scroll_to(0.0);
        assert!(app.handle_picker_pointer(
            PointerKind::Axis { dx: 0.0, dy: 15.0 },
            x,
            y,
            &mut writer,
            &mut preview,
            2_000
        ));
        assert_eq!(app.picker.scroll.offset, 15.0);
        assert!(!app.picker.flick.is_active());
        app.advance_flick(now + 100, 2_100);
        assert_eq!(app.picker.scroll.offset, 15.0);

        app.picker.scroll.scroll_to(0.0);
        start_glide(&mut app, &mut writer, &mut preview, 300);
        assert!(app.picker.flick.is_active());
        let layout = app.picker_layout(2_400);
        let entry = layout.entry_rect;
        assert!(app.handle_picker_pointer(
            PointerKind::Press(BTN_LEFT),
            entry.x + entry.width / 2.0,
            entry.y + entry.height / 2.0,
            &mut writer,
            &mut preview,
            2_400
        ));
        let pressed = app.picker.scroll.offset;
        app.advance_flick(2_500, 2_500);
        assert_eq!(app.picker.scroll.offset, pressed);
        let _ = app.handle_picker_pointer(
            PointerKind::Release(BTN_LEFT),
            entry.x + entry.width / 2.0,
            entry.y + entry.height / 2.0,
            &mut writer,
            &mut preview,
            2_510,
        );

        start_glide(&mut app, &mut writer, &mut preview, 400);
        assert!(app.picker.flick.is_active());
        let key = WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(0xff54),
            utf8: None,
            pressed: true,
            modifiers: KeyModifiers::default(),
        };
        assert!(app.handle_window_event(&key, &mut writer, &mut preview, 3_000));
        let keyed = app.picker.scroll.offset;
        app.advance_flick(3_100, 3_100);
        assert_eq!(app.picker.scroll.offset, keyed);
        let _ = std::fs::remove_dir_all(dir);
    }
}
