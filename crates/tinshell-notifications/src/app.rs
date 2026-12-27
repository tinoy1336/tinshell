//! Notifications app state, mount migration and daemon-facing actions.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use cairo::ImageSurface;
use serde_json::{Value, json};
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, KeyModifiers, PointerKind, RuntimeControl,
    RuntimeFdWatch, Service, ServiceHooks, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_paths::Deployment;
use tinshell_services::dbus::{DbusError, NameOwner, SessionBus};
use tinshell_services::{NotificationAction, Urgency};

use tinshell_ui::{Key, Modifiers};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, RectI,
    SurfaceDimension, WindowSpec,
};

use crate::actions::{ActionSpawner, ShellActionSpawner, install_screenshot_action_handlers};
use crate::card::card_action_buttons;
use crate::centre::{CentreAction, CentreKeyAction, CentreState};
use crate::commands;
use crate::config;
use crate::daemon::BusTransport;
use crate::notifd::{
    AcceptedNotification, HintValue, InvokeOutcome, NotificationEntry, NotificationInput,
    NotificationStore,
};
use crate::persistence::{GsettingsPersistence, MemoryPersistence, NotificationPersistence};
use crate::popups::{PopupSurfaceState, PopupTarget, popup_blur_region};
use crate::state::NotificationsState;
use crate::style::NotificationStyle;

/// Horizontal travel before a popup press becomes a card drag.
const POPUP_DRAG_START_PX: f64 = 8.0;
/// Vertical travel before a centre touch becomes a list drag.
const CENTRE_TOUCH_DRAG_PX: f64 = 8.0;

#[derive(Debug, Clone, Copy)]
struct CentreTouch {
    start_y: f64,
    last_y: f64,
    dragging: bool,
}

/// One in-process action registered with an internal notification.
pub struct NotifyAction {
    pub id: String,
    pub label: String,
    pub on_invoke: Box<dyn FnMut(String) + Send>,
}

/// Options for an in-process notification with actions.
pub struct NotifyWithAction {
    pub summary: String,
    pub body: String,
    pub app_name: String,
    pub actions: Vec<NotifyAction>,
}

/// Options for a plain in-process notification.
pub struct SimpleNotification {
    pub summary: String,
    pub body: String,
    pub app_name: Option<String>,
    pub urgency: Option<Urgency>,
}

/// One notifications app instance.
pub struct NotificationsApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: NotificationsState,
    pub store: NotificationStore,
    pub persistence: Box<dyn NotificationPersistence>,
    pub centre_visible: bool,
    pub centre: CentreState,
    pub centre_flick: tinshell_ui::scroll::FlickScroll,
    pub flick_clock_ms: u64,
    pub popups: PopupSurfaceState,
    pub popup_surface_width: f64,
    pub popup_surface_height: f64,
    popup_press: Option<PopupsPress>,
    centre_touch: Option<CentreTouch>,
    daemon_bus: Option<SessionBus>,
    control: Option<RuntimeControl>,
    bus_watch: Option<RuntimeFdWatch>,
    wall_offset_ms: Option<i64>,
    centre_render_cache: Option<CentreRenderCache>,
}

struct CentreRenderCache {
    key: u64,
    style: NotificationStyle,
    width: u32,
    height: u32,
    scale: f64,
    surface: ImageSurface,
}

/// Primary-button press that becomes an action, close or swipe on release.
#[derive(Debug, Clone, Copy)]
struct PopupsPress {
    card_id: u32,
    target: PopupTarget,
    origin_x: f64,
}

impl NotificationsApp {
    /// Mount the app with the deployment default persistence backend and
    /// claim the deployment's notification bus name on this mount.
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let persistence: Box<dyn NotificationPersistence> = match env.paths.deployment {
            Deployment::Production => Box::new(GsettingsPersistence::default()),
            Deployment::Development => Box::new(MemoryPersistence::default()),
        };
        let mut app = Self::mount_with(env, args, persistence, now_ms())?;
        app.claim_daemon_name_at_mount();
        std::thread::spawn(crate::svg_icon::prewarm);
        Ok(app)
    }

    fn claim_daemon_name_at_mount(&mut self) {
        let bus_name = self.daemon_bus_name().to_string();
        let Ok(mut bus) = SessionBus::connect_session() else {
            return;
        };
        if matches!(
            bus.request_name(&bus_name),
            Ok(NameOwner::PrimaryOwner | NameOwner::AlreadyOwner)
        ) {
            self.daemon_bus = Some(bus);
            self.ensure_bus_watch();
        }
    }

    /// Install the host setup handle and watch the claimed bus socket.
    pub fn attach_wake(&mut self, control: RuntimeControl) {
        self.control = Some(control);
        self.ensure_bus_watch();
    }

    fn ensure_bus_watch(&mut self) {
        if self.bus_watch.is_some() {
            return;
        }
        let (Some(control), Some(bus)) = (&self.control, &self.daemon_bus) else {
            return;
        };
        if let Ok(stream) = bus.try_clone_stream() {
            self.bus_watch = control.watch_readable(stream).ok();
        }
    }

    /// True when this mount holds the notification bus name.
    pub fn daemon_attached(&self) -> bool {
        self.daemon_bus.is_some()
    }

    /// Serve at most one pending D-Bus call and emit queued signals.
    pub fn poll_daemon(&mut self, timeout_ms: u64) -> Result<bool, DbusError> {
        let Some(mut bus) = self.daemon_bus.take() else {
            return Ok(false);
        };
        let result = self.poll_daemon_with(&mut bus, timeout_ms);
        if result.is_err() {
            self.bus_watch = None;
        }
        self.daemon_bus = Some(bus);
        result
    }

    pub(crate) fn poll_daemon_with<B: BusTransport>(
        &mut self,
        bus: &mut B,
        timeout_ms: u64,
    ) -> Result<bool, DbusError> {
        let mut handled = false;
        let mut pending_error = None;
        loop {
            let wait = if handled {
                std::time::Duration::ZERO
            } else {
                std::time::Duration::from_millis(timeout_ms)
            };
            match bus.next_call(wait) {
                Ok(Some(call)) => match crate::daemon::handle_call(bus, self, &call, now_ms()) {
                    Ok(()) => handled = true,
                    Err(error) => {
                        pending_error = Some(error);
                        break;
                    }
                },
                Ok(None) => break,
                Err(error) => {
                    pending_error = Some(error);
                    break;
                }
            }
        }
        let signals = crate::daemon::emit_signals(bus, self);
        match pending_error {
            Some(error) => Err(error),
            None => signals.map(|_| handled),
        }
    }

    /// Mount with an explicit persistence backend and clock for tests.
    pub fn mount_with(
        env: AppEnv,
        args: &[String],
        persistence: Box<dyn NotificationPersistence>,
        now_ms: i64,
    ) -> Result<Self, AppError> {
        Self::mount_with_spawner(env, args, persistence, now_ms, Arc::new(ShellActionSpawner))
    }

    pub(crate) fn mount_with_spawner(
        env: AppEnv,
        args: &[String],
        persistence: Box<dyn NotificationPersistence>,
        now_ms: i64,
        spawner: Arc<dyn ActionSpawner>,
    ) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "notifications accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let mut config = config::open(&env.paths);
        let mut state = NotificationsState::open(&env.paths);
        config::prune_removed_keys(&mut config);
        migrate_legacy_dnd(&mut config, &mut state);
        let style = NotificationStyle::from_config(&config);
        let mut store = NotificationStore::new();
        let restored = persistence.load();
        if !restored.is_empty() {
            store.seed(restored, now_ms, &style);
        }
        install_screenshot_action_handlers(&mut store, &env.paths.home, spawner);
        let centre = CentreState::new(style.grouping_enabled);
        Ok(Self {
            env,
            config,
            state,
            store,
            persistence,
            centre_visible: false,
            centre,
            centre_flick: tinshell_ui::scroll::FlickScroll::new(),
            flick_clock_ms: 0,
            popups: PopupSurfaceState::new(),
            popup_surface_width: 1280.0,
            popup_surface_height: 800.0,
            popup_press: None,
            centre_touch: None,
            daemon_bus: None,
            control: None,
            bus_watch: None,
            wall_offset_ms: None,
            centre_render_cache: None,
        })
    }

    /// Open an app around a caller-built config and persistence backend.
    pub fn from_parts(
        env: AppEnv,
        config: ConfigStore,
        state: NotificationsState,
        persistence: Box<dyn NotificationPersistence>,
    ) -> Self {
        let style = NotificationStyle::from_config(&config);
        let mut store = NotificationStore::new();
        install_screenshot_action_handlers(
            &mut store,
            &env.paths.home,
            Arc::new(ShellActionSpawner),
        );
        Self {
            env,
            config,
            state,
            store,
            persistence,
            centre_visible: false,
            centre: CentreState::new(style.grouping_enabled),
            centre_flick: tinshell_ui::scroll::FlickScroll::new(),
            flick_clock_ms: 0,
            popups: PopupSurfaceState::new(),
            popup_surface_width: 1280.0,
            popup_surface_height: 800.0,
            popup_press: None,
            centre_touch: None,
            daemon_bus: None,
            control: None,
            bus_watch: None,
            wall_offset_ms: None,
            centre_render_cache: None,
        }
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("notifications");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn style(&self) -> NotificationStyle {
        NotificationStyle::from_config(&self.config)
    }

    pub fn dnd(&self) -> bool {
        self.state.dnd_enabled()
    }

    pub fn set_dnd(&mut self, enabled: bool) {
        if enabled == self.dnd() {
            return;
        }
        self.state.set_dnd_enabled(enabled);
    }

    pub fn persist(&self) -> bool {
        let entries = self.store.unresolved_entries();
        self.persistence.save(&entries)
    }

    /// Accept one notification and persist unresolved entries.
    pub fn accept_notification(
        &mut self,
        input: NotificationInput,
        now_ms: i64,
    ) -> AcceptedNotification {
        let style = self.style();
        let accepted = self
            .store
            .accept(input, now_ms, &style, self.centre_visible, self.dnd());
        self.persist();
        self.sync_centre(now_ms);
        self.sync_popups(now_ms);
        accepted
    }

    /// Close a notification from its sender.
    pub fn close_notification(&mut self, id: u32) -> bool {
        if self.store.close_by_client(id) {
            self.persist();
            let now = now_ms();
            self.sync_centre(now);
            self.sync_popups(now);
            true
        } else {
            false
        }
    }

    /// Earliest popup expiry deadline in milliseconds.
    pub fn next_expiry_ms(&self) -> Option<u64> {
        self.store.next_expiry_ms()
    }

    /// Earliest popup transition frame or exit-drop deadline in wall milliseconds.
    pub fn next_animation_deadline_ms(&self, wall_now_ms: u64) -> Option<u64> {
        if !self.popups.has_animations() {
            return None;
        }
        self.popups
            .next_animation_deadline_ms(&self.style(), wall_now_ms)
    }

    /// Earliest expiry or popup frame deadline in wall milliseconds.
    pub fn next_deadline_wall_ms_at(&self, wall_now_ms: u64) -> Option<u64> {
        let expiry = self.next_expiry_ms();
        let animation = self.next_animation_deadline_ms(wall_now_ms);
        match (expiry, animation) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Earliest expiry or popup frame deadline at the current wall clock.
    pub fn next_deadline_wall_ms(&self) -> Option<u64> {
        self.next_deadline_wall_ms_at(now_ms().max(0) as u64)
    }

    /// Earliest app deadline in runtime monotonic milliseconds for host wakeups.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let wall = self.wall_offset_ms.and_then(|offset| {
            self.next_deadline_wall_ms()
                .map(|deadline| wall_deadline_to_monotonic(deadline, offset))
        });
        let flick = self
            .centre_flick
            .next_deadline_ms(self.flick_clock_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(self.flick_clock_ms as f64) as u64);
        match (wall, flick) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Run one service tick at an explicit runtime monotonic and wall clock.
    /// The wall clock drives expiry because CLOCK_MONOTONIC pauses during
    /// suspend while notification deadlines stay wall-clock timestamps.
    pub fn service_tick_at(&mut self, runtime_now_ms: u64, wall_now_ms: i64) {
        let runtime_ms = i64::try_from(runtime_now_ms).unwrap_or(i64::MAX);
        self.wall_offset_ms = Some(wall_now_ms.saturating_sub(runtime_ms));
        self.flick_clock_ms = runtime_now_ms;
        self.centre
            .advance_flick(&mut self.centre_flick, runtime_now_ms as f64);
        let _ = self.expire_due(wall_now_ms);
    }

    /// Attach daemon polling and popup timers to a service loop. Deadlines use
    /// wall-clock milliseconds while the loop reports monotonic milliseconds,
    /// so the hooks translate through the current offset.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        let wall_offset_ms = now_ms() - service.runtime.now_ms() as i64;
        service.state.wall_offset_ms = Some(wall_offset_ms);
        service.set_hooks(Self::service_hooks());
    }

    /// Build the service hooks. Each tick refreshes the wall-to-monotonic offset
    /// so host wake deadlines survive a monotonic pause across suspend.
    pub fn service_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_poll(|app: &mut NotificationsApp| {
                let _ = app.poll_daemon(0);
            })
            .with_deadline(|app| app.next_deadline_ms())
            .with_tick(|app, runtime_now_ms| {
                app.service_tick_at(runtime_now_ms, now_ms());
            })
    }

    /// Expire due popup timers.
    pub fn expire_due(&mut self, now_ms: i64) -> Vec<u32> {
        let expired = self.store.expire_due(now_ms);
        if !expired.is_empty() {
            self.persist();
            self.sync_centre(now_ms);
        }
        self.sync_popups(now_ms);
        expired
    }

    pub fn dismiss(&mut self, id: u32) -> bool {
        let changed = self.store.dismiss(id);
        if changed {
            self.persist();
            self.sync_centre(now_ms());
            self.sync_popups(now_ms());
        }
        changed
    }

    pub fn forget(&mut self, id: u32) -> bool {
        let changed = self.store.forget(id);
        if changed {
            self.persist();
            self.sync_centre(now_ms());
            self.sync_popups(now_ms());
        }
        changed
    }

    pub fn close_all(&mut self) {
        self.store.close_all();
        self.persist();
        self.sync_centre(now_ms());
        self.sync_popups(now_ms());
    }

    pub fn invoke(&mut self, id: u32, action_id: Option<&str>) -> InvokeOutcome {
        let hide = self.style().hide_on_action;
        let result = self.store.invoke(id, action_id, hide);
        if !matches!(
            result,
            InvokeOutcome::Missing | InvokeOutcome::UnknownAction
        ) {
            self.persist();
            self.sync_centre(now_ms());
            self.sync_popups(now_ms());
        }
        result
    }

    pub fn register_action_handler(
        &mut self,
        action_id: impl Into<String>,
        handler: crate::notifd::ActionHandler,
    ) {
        self.store.register_action_handler(action_id, handler);
    }

    /// Send an in-process notification whose actions call back directly.
    pub fn notify_with_action(
        &mut self,
        mut options: NotifyWithAction,
        now_ms: i64,
    ) -> AcceptedNotification {
        let mut actions = Vec::new();
        for action in &mut options.actions {
            let callback = std::mem::replace(&mut action.on_invoke, Box::new(|_: String| {}));
            let mut callback = callback;
            self.store.register_action_handler(
                action.id.clone(),
                Box::new(move |entry| {
                    callback(entry.body.clone());
                }),
            );
            actions.push(NotificationAction {
                id: action.id.clone(),
                label: action.label.clone(),
            });
        }
        let input = NotificationInput {
            app_name: if options.app_name.is_empty() {
                "ScreenGrab".to_string()
            } else {
                options.app_name
            },
            summary: options.summary,
            body: options.body,
            actions,
            ..NotificationInput::default()
        };
        self.accept_notification(input, now_ms)
    }

    /// Send a plain in-process notification.
    pub fn notify(&mut self, options: SimpleNotification, now_ms: i64) -> AcceptedNotification {
        let mut hints = std::collections::BTreeMap::new();
        let urgency = options.urgency.unwrap_or(Urgency::Normal);
        hints.insert("urgency".to_string(), HintValue::Byte(urgency.hint_byte()));
        let input = NotificationInput {
            app_name: options.app_name.unwrap_or_else(|| "TINSHELL".to_string()),
            summary: options.summary,
            body: options.body,
            hints,
            ..NotificationInput::default()
        };
        self.accept_notification(input, now_ms)
    }

    pub fn toggle_centre(&mut self) {
        if self.centre_visible {
            self.hide_centre();
        } else {
            self.show_centre();
        }
    }

    pub fn show_centre(&mut self) {
        self.centre_visible = true;
        self.centre.visible = true;
        self.centre_touch = None;
        self.centre_flick.cancel();
        self.sync_centre(now_ms());
        self.sync_popups(now_ms());
    }

    pub fn hide_centre(&mut self) {
        self.centre_visible = false;
        self.centre.visible = false;
        self.centre.clear_retained_height();
        self.centre_touch = None;
        self.centre_flick.cancel();
    }

    /// Refresh centre groups, geometry and scroll bounds from the history.
    pub fn sync_centre(&mut self, now_ms: i64) {
        let style = self.style();
        self.centre.set_grouping(style.grouping_enabled);
        let history: Vec<NotificationEntry> = self.store.history().into_iter().cloned().collect();
        self.centre.sync(
            &history,
            &style,
            now_ms,
            self.store.inhibitors().len(),
            self.dnd(),
        );
    }

    /// Refresh the popup surface stack from the live popup entries.
    pub fn sync_popups(&mut self, now_ms: i64) {
        if self.store.popup_ids().is_empty() && !self.popups.visible {
            return;
        }
        let style = self.style();
        let entries: Vec<NotificationEntry> =
            self.store.popup_entries().into_iter().cloned().collect();
        self.popups.resolve_images(&entries, &style);
        self.popups
            .reconcile(&entries, &style, now_ms.max(0) as u64);
    }

    pub fn centre_debug(&mut self) -> String {
        self.sync_centre(now_ms());
        let history: Vec<NotificationEntry> = self.store.history().into_iter().cloned().collect();
        self.centre.debug(&history, &self.style(), self.dnd())
    }

    pub fn debug_dump(&self, id: u32) -> Option<String> {
        let entry = self.store.live_entry(id)?;
        let mut hints = serde_json::Map::new();
        for key in ["image-path", "image_data", "icon_data"] {
            if let Some(value) = entry.hint(key) {
                let text = value.debug_text();
                let clipped: String = text.chars().take(60).collect();
                hints.insert(key.to_string(), Value::String(clipped));
            }
        }
        if let Some(image) = &entry.image
            && !hints.contains_key("image-path")
        {
            let clipped: String = image.chars().take(60).collect();
            hints.insert("image-path".to_string(), Value::String(clipped));
        }
        let value = json!({
            "id": entry.id,
            "app_name": entry.app_name,
            "app_icon": entry.app_icon,
            "desktop_entry": entry.desktop_entry.clone().unwrap_or_default(),
            "summary": entry.summary,
            "image": entry.image,
            "hints": hints,
        });
        Some(value.to_string())
    }

    /// D-Bus name owned by this deployment's notifications daemon.
    pub fn daemon_bus_name(&self) -> &str {
        crate::identity::daemon_bus_name(self.env.identity.service_names())
    }

    /// Apply one centre click action to app state.
    pub fn apply_centre_action(&mut self, action: CentreAction) {
        match action {
            CentreAction::ToggleDnd => self.set_dnd(!self.dnd()),
            CentreAction::ClearAll => self.close_all(),
            CentreAction::ClearInhibitors => {
                self.store.clear_inhibitors();
                self.sync_centre(now_ms());
            }
            CentreAction::ToggleGroup(key) => {
                self.centre.toggle_group(&key);
                let history: Vec<NotificationEntry> =
                    self.store.history().into_iter().cloned().collect();
                let style = self.style();
                self.centre.sync(
                    &history,
                    &style,
                    now_ms(),
                    self.store.inhibitors().len(),
                    self.dnd(),
                );
            }
            CentreAction::ClearGroup(key) => {
                let ids: Vec<u32> = self
                    .centre
                    .groups
                    .iter()
                    .filter(|group| group.key == key)
                    .flat_map(|group| group.items.iter().map(|entry| entry.id))
                    .collect();
                for id in ids {
                    self.forget(id);
                }
            }
            CentreAction::InvokeDefault(id) => {
                self.invoke(id, None);
            }
            CentreAction::Forget(id) => {
                self.forget(id);
            }
            CentreAction::Action { id, index } => {
                let style = self.style();
                let Some(entry) = self.store.live_entry(id).cloned() else {
                    return;
                };
                let buttons = card_action_buttons(&entry, entry.live, &style);
                let Some(button) = buttons.get(index) else {
                    return;
                };
                if let Some(action_id) = button.action_id.clone() {
                    self.invoke(id, Some(&action_id));
                } else if button.copy_code.is_some() {
                    self.dismiss(id);
                }
            }
            CentreAction::None => {}
        }
    }

    /// Handle one centre key press.
    pub fn handle_centre_key(&mut self, key: Key, modifiers: Modifiers) -> CentreKeyAction {
        let action = self.centre.apply_key(key, modifiers);
        match &action {
            CentreKeyAction::Hide => self.hide_centre(),
            CentreKeyAction::InvokeDefault(id) => {
                self.invoke(*id, None);
            }
            CentreKeyAction::Forget(id) => {
                self.forget(*id);
            }
            CentreKeyAction::CloseAll => self.close_all(),
            CentreKeyAction::ToggleDnd => self.set_dnd(!self.dnd()),
            CentreKeyAction::Action { id, action_id } => {
                self.invoke(*id, Some(action_id));
            }
            CentreKeyAction::None => {}
        }
        action
    }
}

fn migrate_legacy_dnd(config: &mut ConfigStore, state: &mut NotificationsState) {
    if !state.store.get("dndEnabled").is_some_and(Value::is_boolean)
        && let Some(legacy) = config::legacy_dnd(config)
    {
        state.set_dnd_enabled(legacy);
    }
    config::prune_legacy_dnd(config);
}

fn centre_render_key(
    centre: &CentreState,
    history: &[&NotificationEntry],
    _style: &NotificationStyle,
    now_sec: i64,
    width: u32,
    height: u32,
    scale: f64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    width.hash(&mut hasher);
    height.hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    centre.visible.hash(&mut hasher);
    centre.grouping_on.hash(&mut hasher);
    centre.expanded_key.hash(&mut hasher);
    centre.selected_id.hash(&mut hasher);
    centre.scroll.offset.to_bits().hash(&mut hasher);
    centre.hovered_hit.hash(&mut hasher);
    centre.inhibitors_count.hash(&mut hasher);
    centre.dnd.hash(&mut hasher);
    history.len().hash(&mut hasher);
    for entry in history {
        entry.id.hash(&mut hasher);
        entry.live.hash(&mut hasher);
        entry.time.hash(&mut hasher);
        format!("{:?}", entry.urgency).hash(&mut hasher);
        entry.app_name.hash(&mut hasher);
        entry.app_icon.hash(&mut hasher);
        entry.desktop_entry.hash(&mut hasher);
        entry.summary.hash(&mut hasher);
        entry.body.hash(&mut hasher);
        entry.image.hash(&mut hasher);
        entry.resident.hash(&mut hasher);
        entry.transient.hash(&mut hasher);
        for action in &entry.actions {
            action.id.hash(&mut hasher);
            action.label.hash(&mut hasher);
        }
        format!("{:?}", entry.hints).hash(&mut hasher);
        crate::card::relative_time(now_sec, entry.time).hash(&mut hasher);
    }
    hasher.finish()
}

fn copy_surface(source: &ImageSurface) -> Result<ImageSurface, String> {
    let out = ImageSurface::create(cairo::Format::ARgb32, source.width(), source.height())
        .map_err(|error| error.to_string())?;
    let cr = cairo::Context::new(&out).map_err(|error| error.to_string())?;
    cr.set_source_surface(source, 0.0, 0.0)
        .map_err(|error| error.to_string())?;
    let _ = cr.paint();
    drop(cr);
    out.flush();
    Ok(out)
}

/// Wall-clock milliseconds for live calls.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn map_axis_source(source: tinshell_app::AxisSource) -> tinshell_ui::scroll::ScrollSource {
    match source {
        tinshell_app::AxisSource::Wheel => tinshell_ui::scroll::ScrollSource::Wheel,
        tinshell_app::AxisSource::Finger => tinshell_ui::scroll::ScrollSource::Finger,
        tinshell_app::AxisSource::Continuous => tinshell_ui::scroll::ScrollSource::Continuous,
        tinshell_app::AxisSource::Unknown => tinshell_ui::scroll::ScrollSource::Unknown,
    }
}

fn wall_deadline_to_monotonic(deadline_ms: u64, wall_offset_ms: i64) -> u64 {
    let mapped = i128::from(deadline_ms) - i128::from(wall_offset_ms);
    mapped.clamp(0, i128::from(u64::MAX)) as u64
}

fn map_window_key(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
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

fn map_window_modifiers(modifiers: KeyModifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

impl WindowApplication for NotificationsApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let mut bindings = Vec::new();
        if self.centre_visible {
            let (width, height) = self.centre.render_size();
            let width = width.max(1.0).round() as u32;
            let height = height.max(1.0).round() as u32;
            let spec = WindowSpec::layer(
                LayerSurfaceSpec::new(
                    self.env
                        .identity
                        .layer_namespace(LayerNamespace::NotificationsCentre),
                    Layer::Top,
                )
                .anchors(Anchors::TOP)
                .keyboard(KeyboardInteractivity::Exclusive)
                .exclusive_zone(-1)
                .size(SurfaceDimension::Px(width), SurfaceDimension::Px(height)),
            );
            bindings.push(WindowBinding::new("centre", spec));
        }
        if self.popups.visible {
            let style = self.style();
            let entries: Vec<NotificationEntry> =
                self.store.popup_entries().into_iter().cloned().collect();
            let now = now_ms().max(0) as u64;
            let frame = self
                .popups
                .frame(&entries, &style, now, self.popup_surface_width);
            let height =
                self.popups
                    .layer_surface_height(&entries, &style, now, self.popup_surface_width);
            let spec = WindowSpec::layer(
                LayerSurfaceSpec::new(
                    self.env
                        .identity
                        .layer_namespace(LayerNamespace::NotificationsPopup),
                    Layer::Overlay,
                )
                .anchors(Anchors::TOP.union(Anchors::LEFT).union(Anchors::RIGHT))
                .keyboard(KeyboardInteractivity::None)
                .exclusive_zone(-1)
                .size(SurfaceDimension::Auto, SurfaceDimension::Px(height))
                .blur_region(popup_blur_region(&frame, style.radius)),
            );
            let binding = WindowBinding::new("popups", spec);
            if let Some(rect) = frame.input_region {
                let mut region = tinshell_window::InputRegion::new();
                region.add(RectI::new(rect.x, rect.y, rect.width, rect.height));
                bindings.push(binding.input_region(region));
            } else {
                bindings.push(binding);
            }
        }
        bindings
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        match key {
            "centre" => self.handle_centre_window_event(event),
            "popups" => self.handle_popups_window_event(event),
            _ => {}
        }
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let style = self.style();
        match key {
            "centre" => {
                let now_sec = now_ms().div_euclid(1000);
                let history_refs = self.store.history();
                let render_key = centre_render_key(
                    &self.centre,
                    &history_refs,
                    &style,
                    now_sec,
                    width,
                    height,
                    scale,
                );
                if let Some(cache) = &self.centre_render_cache
                    && cache.key == render_key
                    && cache.style == style
                    && cache.width == width
                    && cache.height == height
                    && cache.scale.to_bits() == scale.to_bits()
                {
                    return copy_surface(&cache.surface);
                }
                let history: Vec<NotificationEntry> = history_refs.into_iter().cloned().collect();
                let surface = self
                    .centre
                    .render_surface(&history, &style, now_sec, scale)
                    .map_err(|error| error.to_string())?;
                let cached = copy_surface(&surface)?;
                self.centre_render_cache = Some(CentreRenderCache {
                    key: render_key,
                    style,
                    width,
                    height,
                    scale,
                    surface: cached,
                });
                Ok(surface)
            }
            "popups" => {
                self.popup_surface_width = f64::from(width.max(1));
                self.popup_surface_height = f64::from(height.max(1));
                let entries: Vec<NotificationEntry> =
                    self.store.popup_entries().into_iter().cloned().collect();
                let now = now_ms().max(0) as u64;
                self.popups
                    .render_surface(
                        &entries,
                        &style,
                        now,
                        scale,
                        self.popup_surface_width,
                        self.popup_surface_height,
                    )
                    .map_err(|error| error.to_string())
            }
            other => Err(format!("unknown notifications window '{other}'")),
        }
    }

    fn output_event(&mut self, event: &tinshell_app::OutputEvent) {
        let info = &event.output;
        let width = if info.mode_width > 0 {
            f64::from(info.mode_width)
        } else if info.physical_width > 0 {
            f64::from(info.physical_width)
        } else {
            return;
        };
        let height = if info.mode_height > 0 {
            f64::from(info.mode_height)
        } else {
            f64::from(info.physical_height.max(0))
        };
        let scale = if info.scale > 0 {
            f64::from(info.scale)
        } else {
            1.0
        };
        self.popup_surface_width = (width / scale).max(1.0);
        self.popup_surface_height = (height / scale).max(1.0);
    }
}

impl NotificationsApp {
    fn handle_centre_window_event(&mut self, event: &WindowEvent) {
        if matches!(
            event,
            WindowEvent::Key { pressed: true, .. }
                | WindowEvent::Pointer {
                    kind: PointerKind::Press(_),
                    ..
                }
                | WindowEvent::Touch {
                    phase: tinshell_app::TouchPhase::Down,
                    ..
                }
        ) {
            self.centre_flick.cancel();
        }
        match event {
            WindowEvent::Configure { .. } => {}
            WindowEvent::Close(_) => self.hide_centre(),
            WindowEvent::Focus { focused: false, .. } => self.hide_centre(),
            WindowEvent::Focus { .. } => {}
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                let Some(key) = map_window_key(*keysym, utf8.as_deref()) else {
                    return;
                };
                let mods = map_window_modifiers(*modifiers);
                let _ = self.handle_centre_key(key, mods);
            }
            WindowEvent::Key { .. } => {}
            WindowEvent::Pointer { kind, x, y, .. } => match kind {
                PointerKind::Enter | PointerKind::Motion => self.centre.hover_at(*x, *y),
                PointerKind::Leave => self.centre.hovered_hit = None,
                PointerKind::Press(button) if *button == 0x110 => {
                    let action = self.centre.click(*x, *y);
                    self.apply_centre_action(action);
                }
                PointerKind::Axis { dy, .. } if *dy != 0.0 => {
                    self.centre_flick.input(
                        0.0,
                        *dy,
                        tinshell_ui::scroll::ScrollSource::Wheel,
                        false,
                        self.flick_clock_ms,
                    );
                    let _ = self.centre.scroll_frame_by(*dy);
                }
                PointerKind::ScrollAxis {
                    dx,
                    dy,
                    source,
                    stop,
                    timestamp_ms,
                } => {
                    self.flick_clock_ms = *timestamp_ms;
                    let source = map_axis_source(*source);
                    self.centre_flick
                        .input(*dx, *dy, source, *stop, *timestamp_ms);
                    if *dy != 0.0 {
                        let _ = self.centre.scroll_frame_by(*dy);
                    }
                }
                PointerKind::Release(_) | PointerKind::Press(_) | PointerKind::Axis { .. } => {}
            },
            WindowEvent::Touch { phase, x, y, .. } => match phase {
                tinshell_app::TouchPhase::Down => {
                    self.centre_touch = Some(CentreTouch {
                        start_y: *y,
                        last_y: *y,
                        dragging: false,
                    });
                }
                tinshell_app::TouchPhase::Motion => {
                    let Some(touch) = self.centre_touch.as_mut() else {
                        return;
                    };
                    let dy = touch.last_y - *y;
                    touch.last_y = *y;
                    if (touch.last_y - touch.start_y).abs() >= CENTRE_TOUCH_DRAG_PX {
                        touch.dragging = true;
                    }
                    if touch.dragging && dy != 0.0 {
                        let _ = self.centre.scroll_frame_by(dy);
                    }
                }
                tinshell_app::TouchPhase::Up => {
                    let Some(touch) = self.centre_touch.take() else {
                        return;
                    };
                    if !touch.dragging {
                        let action = self.centre.click(*x, *y);
                        self.apply_centre_action(action);
                    }
                }
                tinshell_app::TouchPhase::Cancel => {
                    self.centre_touch = None;
                }
            },
            _ => {}
        }
    }

    fn handle_popups_window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::Configure { width, height, .. } => {
                self.popup_surface_width = f64::from((*width).max(1));
                self.popup_surface_height = f64::from((*height).max(1));
            }
            WindowEvent::Pointer { kind, x, y, .. } => match kind {
                PointerKind::Enter | PointerKind::Motion => self.popup_pointer_move(*x, *y),
                PointerKind::Leave => self.popups.hovered = None,
                PointerKind::Press(button) => self.popup_pointer_press(*button, *x, *y),
                PointerKind::Release(button) if *button == 0x110 => {
                    self.popup_pointer_release(*x, *y);
                }
                PointerKind::Release(_)
                | PointerKind::Axis { .. }
                | PointerKind::ScrollAxis { .. } => {}
            },
            WindowEvent::Touch { phase, x, y, .. } => match phase {
                tinshell_app::TouchPhase::Down => self.popup_pointer_press(0x110, *x, *y),
                tinshell_app::TouchPhase::Motion => self.popup_pointer_move(*x, *y),
                tinshell_app::TouchPhase::Up => self.popup_pointer_release(*x, *y),
                tinshell_app::TouchPhase::Cancel => {
                    self.popup_press = None;
                    self.popups.swipe = None;
                }
            },
            WindowEvent::Close(_) | WindowEvent::Focus { .. } | WindowEvent::Key { .. } => {}
            _ => {}
        }
    }

    fn popup_pointer_move(&mut self, x: f64, y: f64) {
        let style = self.style();
        let now = now_ms().max(0) as u64;
        let entries: Vec<NotificationEntry> =
            self.store.popup_entries().into_iter().cloned().collect();
        self.popups.hovered =
            self.popups
                .hit_test(&entries, &style, now, self.popup_surface_width, x, y);
        if let Some(press) = self.popup_press
            && press.target == PopupTarget::Card
        {
            let dx = x - press.origin_x;
            if dx.abs() >= POPUP_DRAG_START_PX {
                self.popups.set_swipe(press.card_id, dx, &style);
            }
        }
    }

    fn popup_pointer_press(&mut self, button: u32, x: f64, y: f64) {
        let style = self.style();
        let now = now_ms().max(0) as u64;
        let entries: Vec<NotificationEntry> =
            self.store.popup_entries().into_iter().cloned().collect();
        let Some(hit) = self
            .popups
            .hit_test(&entries, &style, now, self.popup_surface_width, x, y)
        else {
            return;
        };
        if button != 0x110 {
            self.dismiss(hit.card_id);
            return;
        }
        self.popups.swipe = None;
        self.popup_press = Some(PopupsPress {
            card_id: hit.card_id,
            target: hit.target,
            origin_x: x,
        });
    }

    fn popup_pointer_release(&mut self, x: f64, y: f64) {
        let style = self.style();
        let Some(press) = self.popup_press.take() else {
            return;
        };
        let swipe = self.popups.swipe.take();
        if let Some((swipe_id, dx)) = swipe {
            if swipe_id == press.card_id && PopupSurfaceState::swipe_passes(dx, &style) {
                self.dismiss(press.card_id);
            }
            return;
        }
        if (x - press.origin_x).abs() >= POPUP_DRAG_START_PX {
            return;
        }
        let now = now_ms().max(0) as u64;
        let entries: Vec<NotificationEntry> =
            self.store.popup_entries().into_iter().cloned().collect();
        let Some(hit) = self
            .popups
            .hit_test(&entries, &style, now, self.popup_surface_width, x, y)
        else {
            return;
        };
        if hit.card_id != press.card_id || hit.target != press.target {
            return;
        }
        match hit.target {
            PopupTarget::Close => {
                self.dismiss(press.card_id);
            }
            PopupTarget::Action(index) => {
                let action_id = self
                    .store
                    .live_entry(press.card_id)
                    .and_then(|entry| entry.actions.get(index))
                    .map(|action| action.id.clone());
                if let Some(action_id) = action_id {
                    self.invoke(press.card_id, Some(&action_id));
                }
            }
            PopupTarget::Card => {
                self.invoke(press.card_id, None);
            }
        }
    }
}

impl ConfigApp for NotificationsApp {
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
    use crate::notifd::{ClosedReason, DaemonSignal};
    use crate::persistence::MemoryPersistence;
    use crate::test_support::ShortTempDir;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tinshell_app::AppIdentity;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::{Key, Modifiers};

    fn test_env(name: &str) -> (AppEnv, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-app-{}-{name}",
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
        (
            AppEnv {
                identity: AppIdentity::development("notifications", "notifications"),
                paths,
            },
            dir,
        )
    }

    struct PrivateBus {
        child: std::process::Child,
        _dir: ShortTempDir,
        address: String,
    }

    impl PrivateBus {
        fn start(name: &str) -> Self {
            use std::io::{BufRead, BufReader};
            use std::process::{Command, Stdio};
            let dir = ShortTempDir::new(name);
            let sock = dir.join("bus.sock");
            let address = format!("unix:path={}", sock.display());
            let stderr_path = dir.join("dbus.stderr");
            let stderr = std::fs::File::create(&stderr_path).unwrap();
            let mut child = Command::new("dbus-daemon")
                .args([
                    "--session",
                    "--nofork",
                    "--print-address=1",
                    "--nopidfile",
                    &format!("--address={address}"),
                ])
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .stdout(Stdio::piped())
                .stderr(Stdio::from(stderr))
                .spawn()
                .expect("private dbus-daemon starts");
            let stdout = child.stdout.take().unwrap();
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut line = String::new();
                let _ = BufReader::new(stdout).read_line(&mut line);
                let _ = sender.send(line.trim().to_string());
            });
            let printed = receiver
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap_or_default();
            if !printed.starts_with("unix:path=") {
                let _ = child.kill();
                let _ = child.wait();
                let detail = std::fs::read_to_string(&stderr_path).unwrap_or_default();
                drop(dir);
                panic!(
                    "private dbus-daemon did not report an address (stderr: {})",
                    detail.trim()
                );
            }
            Self {
                child,
                _dir: dir,
                address: printed,
            }
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn restored_entry(id: u32, summary: &str, urgency: Urgency, time: i64) -> NotificationEntry {
        NotificationEntry {
            id,
            app_name: "Chat".into(),
            app_icon: String::new(),
            desktop_entry: None,
            summary: summary.into(),
            body: "body".into(),
            urgency,
            live: true,
            time,
            actions: vec![],
            hints: Default::default(),
            image: None,
            resident: false,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: None,
            sound_name: None,
            sound_file: None,
            suppress_sound: false,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn mount_migrates_removed_keys_and_legacy_dnd_then_seeds_restored_entries() {
        let (env, dir) = test_env("migrate");
        let config_path = env.paths.config_file("notifications");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(
            &config_path,
            r#"{
  "centre": {"width": 480, "minHeight": 200, "maxHeight": 640, "height": 600},
  "appearance": {"bodyImageWidth": 200, "bodyImageHeight": 100},
  "popup": {"timeout": 12, "timeoutLow": 6},
  "dnd": {"enabled": true}
}
"#,
        )
        .unwrap();
        let restored = vec![
            restored_entry(5, "older", Urgency::Low, 1_000),
            restored_entry(6, "critical", Urgency::Critical, 2_000),
        ];
        let persistence = MemoryPersistence::new(restored);
        let app = NotificationsApp::mount_with(env, &[], Box::new(persistence), 10_000).unwrap();
        assert!(app.dnd());
        assert!(app.state.store.path().exists());
        assert!(app.state.dnd_enabled());
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(document.get("dnd").is_none());
        assert!(document["centre"].get("height").is_none());
        assert!(document["appearance"].get("bodyImageWidth").is_none());
        assert!(document["appearance"].get("bodyImageHeight").is_none());
        assert_eq!(document["popup"]["timeout"], json!(12));
        assert_eq!(document["centre"]["minHeight"], json!(200));
        let mut reloaded = app.config.clone();
        assert!(reloaded.reload().is_ok());
        assert!(app.store.popup_ids().is_empty());
        let history: Vec<u32> = app.store.history().iter().map(|e| e.id).collect();
        assert_eq!(history, vec![6, 5]);
        assert_eq!(app.store.next_id(), 6);
        assert_eq!(app.store.expiry_deadline(5), Some(16_000));
        assert_eq!(app.store.expiry_deadline(6), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_hooks_poll_daemon_and_expire_popups_on_deadline() {
        let (env, dir) = test_env("hooks");
        let base = now_ms() - 14_990;
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
                .unwrap();
        let accepted = app.accept_notification(NotificationInput::new("chat", "one", "body"), base);
        assert!(app.store.live_entry(accepted.id).is_some());
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        NotificationsApp::attach_service_hooks(&mut service);
        let started = std::time::Instant::now();
        let deadline = started + std::time::Duration::from_secs(2);
        while service.state.store.live_entry(accepted.id).is_some()
            && std::time::Instant::now() < deadline
        {
            let _ = service
                .poll(Some(std::time::Duration::from_millis(20)))
                .unwrap();
        }
        assert!(service.state.store.live_entry(accepted.id).is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn urgency_input(summary: &str, urgency: u8) -> NotificationInput {
        let mut input = NotificationInput::new("chat", summary, "body");
        input
            .hints
            .insert("urgency".to_string(), HintValue::Byte(urgency));
        input
    }

    #[test]
    fn service_tick_at_expires_popups_by_tier_and_runs_exit_transitions() {
        let (env, dir) = test_env("tick-tiers");
        let base = 1_000_000;
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
                .unwrap();
        let normal = app.accept_notification(urgency_input("normal", 1), base);
        let low = app.accept_notification(urgency_input("low", 0), base);
        let critical = app.accept_notification(urgency_input("critical", 2), base);
        app.service_tick_at(100, base);
        assert_eq!(
            app.next_deadline_wall_ms_at(base as u64),
            Some((base + 16) as u64)
        );
        app.service_tick_at(200, base + 240);
        assert_eq!(
            app.next_deadline_wall_ms_at((base + 240) as u64),
            Some((base + 8_000) as u64)
        );
        app.service_tick_at(300, base + 7_999);
        assert!(app.store.live_entry(low.id).is_some());
        app.service_tick_at(400, base + 8_000);
        assert!(app.store.live_entry(low.id).is_none());
        assert_eq!(app.popups.exiting_ids(), vec![low.id]);
        app.service_tick_at(500, base + 8_239);
        assert_eq!(app.popups.exiting_ids(), vec![low.id]);
        app.service_tick_at(600, base + 8_240);
        assert!(app.popups.exiting_ids().is_empty());
        assert!(app.store.live_entry(normal.id).is_some());
        assert!(app.store.live_entry(critical.id).is_some());
        app.service_tick_at(700, base + 14_999);
        assert!(app.store.live_entry(normal.id).is_some());
        app.service_tick_at(800, base + 15_000);
        assert!(app.store.live_entry(normal.id).is_none());
        app.service_tick_at(900, base + 15_240);
        assert!(app.popups.exiting_ids().is_empty());
        assert!(app.store.live_entry(critical.id).is_some());
        assert!(app.store.popup_ids().contains(&critical.id));
        assert_eq!(app.next_deadline_wall_ms_at((base + 15_240) as u64), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_tick_at_honours_dnd_centre_gate_and_replacement_timers() {
        let (env, dir) = test_env("tick-gates");
        let base = 2_000_000;
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
                .unwrap();
        app.set_dnd(true);
        let suppressed = app.accept_notification(urgency_input("dnd", 1), base);
        assert!(!suppressed.popup_shown);
        assert_eq!(app.store.expiry_deadline(suppressed.id), None);
        let critical = app.accept_notification(urgency_input("critical", 2), base);
        assert!(critical.popup_shown);
        assert_eq!(app.store.expiry_deadline(critical.id), None);
        app.service_tick_at(1_000, base + 60_000);
        assert!(app.store.live_entry(suppressed.id).is_some());
        assert!(app.store.live_entry(critical.id).is_some());
        app.set_dnd(false);
        app.centre_visible = true;
        let centred = app.accept_notification(urgency_input("centre", 1), base + 60_000);
        assert!(!centred.popup_shown);
        assert_eq!(app.store.expiry_deadline(centred.id), None);
        app.service_tick_at(1_500, base + 90_000);
        assert!(app.store.live_entry(centred.id).is_some());
        app.centre_visible = false;
        let first = app.accept_notification(urgency_input("repeat", 1), base + 90_000);
        app.service_tick_at(2_000, base + 100_000);
        assert!(app.store.live_entry(first.id).is_some());
        let mut repeat = urgency_input("repeat-updated", 1);
        repeat.replaces_id = first.id;
        let replaced = app.accept_notification(repeat, base + 100_000);
        assert!(replaced.replaced);
        assert_eq!(replaced.id, first.id);
        assert_eq!(
            app.store.expiry_deadline(first.id),
            Some((base + 115_000) as u64)
        );
        app.service_tick_at(2_100, base + 114_999);
        assert!(app.store.live_entry(first.id).is_some());
        app.service_tick_at(2_200, base + 115_000);
        assert!(app.store.live_entry(first.id).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_tick_at_survives_a_monotonic_pause_across_suspend() {
        let (env, dir) = test_env("tick-suspend");
        let base_wall = 1_800_000_000_000i64;
        let base_runtime = 1_000u64;
        let mut app = NotificationsApp::mount_with(
            env,
            &[],
            Box::new(MemoryPersistence::default()),
            base_wall,
        )
        .unwrap();
        app.service_tick_at(base_runtime, base_wall);
        let wall_after = base_wall + 3_600_000;
        let runtime_after = base_runtime + 50;
        let accepted = app.accept_notification(urgency_input("after-suspend", 1), wall_after);
        assert_eq!(
            app.store.expiry_deadline(accepted.id),
            Some((wall_after + 15_000) as u64)
        );
        app.service_tick_at(runtime_after + 14_999, wall_after + 14_999);
        assert!(app.store.live_entry(accepted.id).is_some());
        app.service_tick_at(runtime_after + 15_000, wall_after + 15_000);
        assert!(app.store.live_entry(accepted.id).is_none());
        let offset = app.wall_offset_ms.unwrap();
        assert_eq!(
            offset,
            wall_after + 15_000 - (runtime_after + 15_000) as i64
        );
        let second = app.accept_notification(urgency_input("next", 1), wall_after + 15_000);
        assert_eq!(
            app.store.expiry_deadline(second.id),
            Some((wall_after + 30_000) as u64)
        );
        assert_eq!(
            wall_deadline_to_monotonic((wall_after + 30_000) as u64, offset),
            runtime_after + 30_000
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mount_without_attach_has_no_bus_and_poll_is_a_noop() {
        let (env, dir) = test_env("no-bus");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        assert!(!app.daemon_attached());
        assert!(!app.poll_daemon(0).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stored_dnd_wins_over_legacy_config_value() {
        let (env, dir) = test_env("dnd-wins");
        let config_path = env.paths.config_file("notifications");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(
            &config_path,
            "{\n  \"dnd\": {\n    \"enabled\": true\n  }\n}\n",
        )
        .unwrap();
        let mut state = NotificationsState::open(&env.paths);
        assert!(state.set_dnd_enabled(false));
        let app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        assert!(!app.dnd());
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(document.get("dnd").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn expiry_dismiss_forget_and_close_all_update_persistence() {
        let (env, dir) = test_env("persist");
        let persistence = MemoryPersistence::default();
        let mut app = NotificationsApp::mount_with(env, &[], Box::new(persistence), 1_000).unwrap();
        let first = app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
        assert_eq!(app.persistence.load().len(), 1);
        assert!(app.expire_due(15_000).is_empty());
        assert_eq!(app.expire_due(16_000), vec![first.id]);
        assert!(app.persistence.load().is_empty());
        let signals = app.store.take_signals();
        assert_eq!(
            signals.first(),
            Some(&DaemonSignal::NotificationClosed {
                id: first.id,
                reason: ClosedReason::Expired
            })
        );
        let second = app.accept_notification(NotificationInput::new("chat", "two", "body"), 20_000);
        assert_eq!(app.persistence.load().len(), 1);
        assert!(app.dismiss(second.id));
        assert!(app.persistence.load().is_empty());
        assert_eq!(app.store.history().len(), 2);
        let third =
            app.accept_notification(NotificationInput::new("chat", "three", "body"), 30_000);
        assert!(app.forget(third.id));
        assert!(app.persistence.load().is_empty());
        assert_eq!(app.store.history().len(), 2);
        app.close_all();
        assert!(app.store.history().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[derive(Default)]
    struct RecordingSpawner {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl crate::actions::ActionSpawner for RecordingSpawner {
        fn spawn_detached(&self, argv: &[String]) -> Result<(), String> {
            self.calls.lock().unwrap().push(argv.to_vec());
            Ok(())
        }
    }

    #[test]
    fn screenshot_actions_route_preview_and_annotate_detached() {
        use tinshell_services::NotificationAction;
        let (env, dir) = test_env("screenshot-actions");
        let router = dir.join("home/.local/bin/tinshell-route");
        std::fs::create_dir_all(router.parent().unwrap()).unwrap();
        std::fs::write(&router, "#!/bin/sh\n").unwrap();
        let router = router.to_string_lossy().into_owned();
        let spawner = Arc::new(RecordingSpawner::default());
        let calls = spawner.calls.clone();
        let mut app = NotificationsApp::mount_with_spawner(
            env,
            &[],
            Box::new(MemoryPersistence::default()),
            1_000,
            spawner,
        )
        .unwrap();
        let image = dir.join("shot.png");
        let path = image.to_string_lossy().into_owned();
        for (action, expected) in [
            (
                "annotate",
                vec![
                    router.clone(),
                    "annotate".to_string(),
                    "open".to_string(),
                    path.clone(),
                ],
            ),
            (
                "preview",
                vec![
                    router.clone(),
                    "media".to_string(),
                    "new".to_string(),
                    path.clone(),
                ],
            ),
        ] {
            let mut input = NotificationInput::new("ScreenGrab", "Screenshot saved", &path);
            input.actions.push(NotificationAction {
                id: "annotate".into(),
                label: "Annotate".into(),
            });
            input.actions.push(NotificationAction {
                id: "preview".into(),
                label: "Preview".into(),
            });
            let accepted = app.accept_notification(input, 1_000);
            let entry = app.store.live_entry(accepted.id).unwrap();
            assert_eq!(entry.actions.len(), 2);
            let buttons = crate::card::card_action_buttons(entry, true, &app.style());
            assert_eq!(
                buttons
                    .iter()
                    .map(|button| button.label.as_str())
                    .collect::<Vec<_>>(),
                vec!["Annotate", "Preview"]
            );
            let _ = app.store.take_signals();
            assert_eq!(
                app.invoke(accepted.id, Some(action)),
                InvokeOutcome::HandledInProcess
            );
            assert_eq!(calls.lock().unwrap().last().unwrap(), &expected);
            assert!(app.store.live_entry(accepted.id).is_none());
            let signals = app.store.take_signals();
            assert!(signals.iter().any(|signal| matches!(
                signal,
                crate::notifd::DaemonSignal::NotificationClosed { id, .. } if *id == accepted.id
            )));
            assert!(
                !signals.iter().any(|signal| matches!(
                    signal,
                    crate::notifd::DaemonSignal::ActionInvoked { .. }
                ))
            );
        }
        assert_eq!(calls.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn notify_with_action_registers_in_process_handlers() {
        let (env, dir) = test_env("actions");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let annotate_seen = seen.clone();
        let preview_seen = seen.clone();
        let accepted = app.notify_with_action(
            NotifyWithAction {
                summary: "Screenshot saved".into(),
                body: "/tmp/shot.png".into(),
                app_name: "ScreenGrab".into(),
                actions: vec![
                    NotifyAction {
                        id: "annotate".into(),
                        label: "Annotate".into(),
                        on_invoke: Box::new(move |body| {
                            annotate_seen
                                .lock()
                                .unwrap()
                                .push(format!("annotate:{body}"));
                        }),
                    },
                    NotifyAction {
                        id: "preview".into(),
                        label: "Preview".into(),
                        on_invoke: Box::new(move |body| {
                            preview_seen.lock().unwrap().push(format!("preview:{body}"));
                        }),
                    },
                ],
            },
            2_000,
        );
        assert_eq!(accepted.id, 1);
        assert_eq!(app.store.popup_ids(), &[1]);
        let entry = app.store.live_entry(1).unwrap();
        assert_eq!(entry.actions.len(), 2);
        assert_eq!(entry.actions[0].id, "annotate");
        assert_eq!(
            app.invoke(1, Some("preview")),
            InvokeOutcome::HandledInProcess
        );
        assert_eq!(
            &*seen.lock().unwrap(),
            &vec!["preview:/tmp/shot.png".to_string()]
        );
        assert!(app.store.live_entry(1).is_none());
        assert!(app.store.popup_ids().is_empty());
        let plain = app.notify(
            SimpleNotification {
                summary: "Hello".into(),
                body: "Body".into(),
                app_name: None,
                urgency: None,
            },
            3_000,
        );
        let entry = app.store.entry(plain.id).unwrap();
        assert_eq!(entry.app_name, "TINSHELL");
        assert_eq!(entry.urgency, Urgency::Normal);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn centre_keys_route_actions_selection_and_close() {
        let (env, dir) = test_env("centre-keys");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let mut input = NotificationInput::new("chat", "one", "body");
        input.actions.push(NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        app.accept_notification(input, 1_000);
        app.accept_notification(NotificationInput::new("mail", "two", "body"), 2_000);
        app.show_centre();
        assert!(app.centre_visible);
        app.handle_centre_key(Key::Down, Modifiers::default());
        assert_eq!(app.centre.selected_id, Some(2));
        app.handle_centre_key(Key::Down, Modifiers::default());
        assert_eq!(app.centre.selected_id, Some(1));
        app.handle_centre_key(Key::Character('1'), Modifiers::default());
        assert!(app.store.live_entry(1).is_none());
        app.handle_centre_key(Key::Down, Modifiers::default());
        app.handle_centre_key(Key::Delete, Modifiers::default());
        let history_ids: Vec<u32> = app.store.history().iter().map(|entry| entry.id).collect();
        assert_eq!(history_ids, vec![1]);
        app.handle_centre_key(
            Key::Character('d'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        assert!(app.dnd());
        app.handle_centre_key(
            Key::Character('c'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        assert!(app.store.history().is_empty());
        app.handle_centre_key(Key::Escape, Modifiers::default());
        assert!(!app.centre_visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn popup_card_rect(app: &mut NotificationsApp) -> (f64, f64, f64, f64) {
        let style = app.style();
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        let frame = app.popups.frame(
            &entries,
            &style,
            now_ms().max(0) as u64,
            app.popup_surface_width,
        );
        let card = frame.cards[0].layout.card;
        (card.x, card.y, card.width, card.height)
    }

    #[test]
    fn popup_pointer_click_swipe_and_secondary_dismiss() {
        let (env, dir) = test_env("popup-pointer");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let window = tinshell_app::WindowId(1);
        let first = app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
        let (x, y, w, h) = popup_card_rect(&mut app);
        let cx = x + w / 2.0;
        let cy = y + h / 2.0;
        app.window_event(
            "popups",
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: cx,
                y: cy,
                modifiers: Default::default(),
                serial: None,
            },
        );
        assert!(app.store.live_entry(first.id).is_some());
        app.window_event(
            "popups",
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Release(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: cx,
                y: cy,
                modifiers: Default::default(),
                serial: None,
            },
        );
        assert!(app.store.live_entry(first.id).is_none());
        assert_eq!(app.store.history().len(), 1);

        let second = app.accept_notification(NotificationInput::new("chat", "two", "body"), 2_000);
        let (x, y, w, h) = popup_card_rect(&mut app);
        let cx = x + w / 2.0;
        let cy = y + h / 2.0;
        app.window_event(
            "popups",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Down,
                id: 1,
                x: cx,
                y: cy,
            },
        );
        app.window_event(
            "popups",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Motion,
                id: 1,
                x: cx + 150.0,
                y: cy,
            },
        );
        assert!(app.popups.swipe.is_some());
        app.window_event(
            "popups",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Up,
                id: 1,
                x: cx + 150.0,
                y: cy,
            },
        );
        assert!(app.store.live_entry(second.id).is_none());

        let third = app.accept_notification(NotificationInput::new("chat", "three", "body"), 3_000);
        let (x, y, w, h) = popup_card_rect(&mut app);
        app.window_event(
            "popups",
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(0x111),
                source: tinshell_app::InputSource::Pointer,
                x: x + w / 2.0,
                y: y + h / 2.0,
                modifiers: Default::default(),
                serial: None,
            },
        );
        assert!(app.store.live_entry(third.id).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn popup_action_point(app: &mut NotificationsApp) -> (f64, f64) {
        let style = app.style();
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        let now = now_ms().max(0) as u64;
        let frame = app
            .popups
            .frame(&entries, &style, now, app.popup_surface_width);
        let action = frame.cards[0].layout.actions[0].rect;
        (
            action.x + action.width / 2.0,
            action.y + action.height / 2.0,
        )
    }

    #[test]
    fn popup_action_buttons_act_on_release_not_press() {
        use tinshell_services::NotificationAction;
        let (env, dir) = test_env("popup-action-release");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let mut input = NotificationInput::new("chat", "action", "body");
        input.actions.push(NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        let accepted = app.accept_notification(input, 1_000);
        let (x, y) = popup_action_point(&mut app);
        let window = tinshell_app::WindowId(1);
        let pointer = |kind: PointerKind, x: f64| WindowEvent::Pointer {
            window,
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        app.window_event("popups", &pointer(PointerKind::Press(0x110), x));
        assert!(
            app.store.take_signals().is_empty(),
            "press must not invoke an action"
        );
        assert!(app.store.live_entry(accepted.id).is_some());
        app.window_event("popups", &pointer(PointerKind::Motion, x + 60.0));
        app.window_event("popups", &pointer(PointerKind::Release(0x110), x + 60.0));
        assert!(app.store.take_signals().is_empty());
        assert!(app.store.live_entry(accepted.id).is_some());
        app.window_event("popups", &pointer(PointerKind::Press(0x110), x));
        app.window_event("popups", &pointer(PointerKind::Release(0x110), x));
        let signals = app.store.take_signals();
        assert!(signals.iter().any(|signal| matches!(
            signal,
            crate::notifd::DaemonSignal::ActionInvoked { id, action_key }
                if *id == accepted.id && action_key == "open"
        )));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn popup_animation_deadlines_combine_with_expiry_and_stop_when_settled() {
        let (env, dir) = test_env("popup-deadlines");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let mut critical = NotificationInput::new("chat", "sticky", "body");
        critical
            .hints
            .insert("urgency".to_string(), HintValue::Byte(2));
        app.accept_notification(critical, 1_000);
        assert_eq!(app.next_deadline_wall_ms_at(1_000), Some(1_016));
        assert_eq!(app.next_deadline_wall_ms_at(1_016), Some(1_032));
        assert_eq!(app.next_deadline_wall_ms_at(1_200), None);
        app.sync_popups(2_000);
        app.store.dismiss(1);
        app.sync_popups(2_000);
        assert_eq!(app.next_deadline_wall_ms_at(2_000), Some(2_016));
        assert_eq!(
            app.next_deadline_wall_ms_at(2_200),
            Some(2_200 + crate::popups::COLLAPSE_LINGER_MS)
        );
        let drop_ms = 2_000 + 200 + crate::popups::COLLAPSE_LINGER_MS as i64;
        app.sync_popups(drop_ms);
        assert_eq!(app.next_deadline_wall_ms_at(drop_ms as u64), None);
        let low = NotificationInput::new("chat", "low", "body");
        app.accept_notification(low, 5_000);
        assert_eq!(app.next_deadline_wall_ms_at(5_000), Some(5_016));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn surface_pixels(surface: &ImageSurface) -> Vec<u8> {
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    #[test]
    fn centre_render_cache_reuses_frames_and_invalidates_on_content_change() {
        let (env, dir) = test_env("centre-cache");
        let base = now_ms();
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
                .unwrap();
        app.show_centre();
        let bindings = app.window_bindings();
        let binding = bindings
            .iter()
            .find(|binding| binding.key == "centre")
            .expect("centre binding");
        let layer = match &binding.spec.kind {
            tinshell_window::WindowKind::Layer(layer) => layer,
            other => panic!("unexpected spec {other:?}"),
        };
        let width = match layer.width {
            SurfaceDimension::Px(width) => width,
            _ => panic!("centre width must be explicit"),
        };
        let height = match layer.height {
            SurfaceDimension::Px(height) => height,
            _ => panic!("centre height must be explicit"),
        };
        assert_eq!(
            (f64::from(width), f64::from(height)),
            app.centre.render_size()
        );
        let first = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
        let second = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
        assert_eq!(first, second, "unchanged centre frames reuse cached pixels");

        app.window_event(
            "centre",
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Motion,
                source: tinshell_app::event::InputSource::Pointer,
                x: 434.0,
                y: 34.0,
                modifiers: Default::default(),
                serial: None,
            },
        );
        let hovered = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
        let repeated = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
        assert_eq!(hovered, repeated, "stationary hover reuses cached frame");
        assert_ne!(hovered, first, "hover changes the centre frame");

        app.set_dnd(true);
        app.sync_centre(base + 10_000);
        let updated = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
        assert_ne!(
            hovered, updated,
            "dnd state change invalidates the centre cache"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_hooks_wake_for_popup_animation_frames() {
        let (env, dir) = test_env("popup-hooks");
        let base = now_ms();
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
                .unwrap();
        let mut critical = NotificationInput::new("chat", "sticky", "body");
        critical
            .hints
            .insert("urgency".to_string(), HintValue::Byte(2));
        app.accept_notification(critical, base);
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        NotificationsApp::attach_service_hooks(&mut service);
        assert!(service.state.next_deadline_ms().is_some());
        let started = std::time::Instant::now();
        let _ = service
            .poll(Some(std::time::Duration::from_millis(500)))
            .unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(150),
            "service did not wake on the popup frame deadline: {:?}",
            started.elapsed()
        );
        let settled = base.max(0) as u64 + 200;
        assert_eq!(service.state.next_deadline_wall_ms_at(settled), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn popup_image_thumbnail_uses_decoded_dimensions_in_live_render() {
        let (env, dir) = test_env("popup-image");
        let fixture = dir.join("artwork.png");
        let bytes = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(320.0, 160.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_ui::Rect::new(0.0, 0.0, 320.0, 160.0),
                    tinshell_ui::Paint::new(0.2, 0.7, 0.3, 1.0),
                );
            },
        )
        .unwrap();
        std::fs::write(&fixture, bytes).unwrap();
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let mut input = NotificationInput::new("chat", "with image", "body");
        input.hints.insert(
            "image-path".to_string(),
            HintValue::String(fixture.to_string_lossy().to_string()),
        );
        let accepted = app.accept_notification(input, 1_000);
        let style = app.style();
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        app.popups.resolve_images(&entries, &style);
        app.popups
            .reconcile(&entries, &style, now_ms().max(0) as u64);
        assert_eq!(app.popups.image_sizes.get(&accepted.id), Some(&(160, 80)));
        let frame = app.popups.frame(
            &entries,
            &style,
            now_ms().max(0) as u64,
            app.popup_surface_width,
        );
        let image = frame.cards[0].layout.body_image.expect("thumbnail box");
        let (expected_w, expected_h) = crate::card::thumbnail_box(160, 80, style.thumbnail_size);
        assert_eq!((image.width, image.height), (expected_w, expected_h));
        let mut with_image = app.render_window("popups", 500, 400, 1.0).unwrap();
        app.popups.image_sizes.clear();
        let mut without_image = app.render_window("popups", 500, 400, 1.0).unwrap();
        assert_ne!(
            with_image.data().unwrap().to_vec(),
            without_image.data().unwrap().to_vec()
        );
        let mut missing = NotificationInput::new("chat", "missing", "body");
        missing.hints.insert(
            "image-path".to_string(),
            HintValue::String(dir.join("missing.png").to_string_lossy().to_string()),
        );
        let missing_accepted = app.accept_notification(missing, 5_000);
        app.sync_popups(5_000);
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        let frame = app
            .popups
            .frame(&entries, &app.style(), 5_000, app.popup_surface_width);
        assert!(
            frame
                .cards
                .iter()
                .find(|card| card.id == missing_accepted.id)
                .unwrap()
                .layout
                .body_image
                .is_none()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn notification_windows_ignore_other_exclusive_zones_and_map_keys() {
        let (env, dir) = test_env("window-specs");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
        app.show_centre();
        let bindings = app.window_bindings();
        let centre = bindings.iter().find(|b| b.key == "centre").unwrap();
        let popups = bindings.iter().find(|b| b.key == "popups").unwrap();
        for binding in [centre, popups] {
            let tinshell_window::WindowKind::Layer(layer) = &binding.spec.kind else {
                panic!("expected layer window");
            };
            assert_eq!(layer.exclusive_zone, -1);
        }
        let window = tinshell_app::WindowId(1);
        app.window_event(
            "centre",
            &WindowEvent::Key {
                window,
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: KeyModifiers::default(),
            },
        );
        assert!(!app.centre_visible);
        app.show_centre();
        app.window_event(
            "centre",
            &WindowEvent::Key {
                window,
                keycode: 0,
                keysym: Some(0xffe5),
                utf8: None,
                pressed: true,
                modifiers: KeyModifiers {
                    caps_lock: true,
                    ..KeyModifiers::default()
                },
            },
        );
        assert!(app.centre_visible);
        app.window_event(
            "centre",
            &WindowEvent::Key {
                window,
                keycode: 0,
                keysym: Some(0xfe20),
                utf8: None,
                pressed: true,
                modifiers: KeyModifiers {
                    shift: true,
                    ..KeyModifiers::default()
                },
            },
        );
        assert!(app.centre.selected_id.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn popup_layer_uses_top_strip_anchors_with_positive_content_height() {
        let (env, dir) = test_env("popup-layer");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
        let bindings = app.window_bindings();
        let popup = bindings.iter().find(|b| b.key == "popups").unwrap();
        let tinshell_window::WindowKind::Layer(layer) = &popup.spec.kind else {
            panic!("expected layer window");
        };
        assert_eq!(layer.layer, Layer::Overlay);
        assert_eq!(
            layer.anchors,
            Anchors::TOP.union(Anchors::LEFT).union(Anchors::RIGHT)
        );
        assert!(!layer.anchors.contains(Anchors::BOTTOM));
        assert_eq!(layer.keyboard, KeyboardInteractivity::None);
        assert_eq!(layer.exclusive_zone, -1);
        assert_eq!(layer.width, SurfaceDimension::Auto);
        let SurfaceDimension::Px(height) = layer.height else {
            panic!("popup layer height must be explicit");
        };
        let style = app.style();
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        let now = now_ms().max(0) as u64;
        let frame = app
            .popups
            .frame(&entries, &style, now, app.popup_surface_width);
        let expected =
            app.popups
                .layer_surface_height(&entries, &style, now, app.popup_surface_width);
        assert_eq!(height, expected);
        assert!(
            f64::from(height)
                >= crate::popups::POPUP_MARGIN_TOP + frame.cards[0].layout.card.height
        );
        let expected_blur = crate::popups::popup_blur_region(&frame, style.radius);
        assert!(!expected_blur.is_empty());
        assert_eq!(layer.blur_region, expected_blur);
        let region = popup.input_region.as_ref().unwrap();
        let rect = region.rects()[0];
        assert_eq!(f64::from(rect.width), style.popup_width);
        assert!(rect.y >= 0);
        assert!(rect.y + rect.height <= height as i32);
        let _ = std::fs::remove_dir_all(dir);
    }

    struct RecordingPresenter {
        next: u32,
        windows: std::collections::BTreeMap<
            tinshell_app::WindowId,
            (
                tinshell_window::WindowSpec,
                Option<tinshell_window::InputRegion>,
            ),
        >,
        destroyed: Vec<tinshell_app::WindowId>,
        presented: Vec<(tinshell_app::WindowId, u32, u32)>,
    }

    impl RecordingPresenter {
        fn new() -> Self {
            Self {
                next: 0,
                windows: std::collections::BTreeMap::new(),
                destroyed: Vec::new(),
                presented: Vec::new(),
            }
        }

        fn layer_height(&self, id: tinshell_app::WindowId) -> u32 {
            let spec = &self.windows[&id].0;
            let tinshell_window::WindowKind::Layer(layer) = &spec.kind else {
                panic!("expected layer window");
            };
            let SurfaceDimension::Px(height) = layer.height else {
                panic!("expected explicit layer height");
            };
            height
        }

        fn configure_popups(
            &mut self,
            bridge: &mut tinshell_app::WindowBridge,
            app: &mut NotificationsApp,
            width: u32,
        ) -> tinshell_app::WindowId {
            let id = bridge.window_id("popups").expect("popup window");
            let height = self.layer_height(id);
            bridge
                .handle_event(
                    self,
                    app,
                    &WindowEvent::Configure {
                        window: id,
                        width,
                        height,
                    },
                )
                .unwrap();
            bridge.present_dirty(self, app).unwrap();
            id
        }
    }

    impl tinshell_app::WindowPresenter for RecordingPresenter {
        fn create_window(
            &mut self,
            spec: tinshell_window::WindowSpec,
            _scale: i32,
        ) -> Result<tinshell_app::WindowId, tinshell_app::HostError> {
            self.next += 1;
            let id = tinshell_app::WindowId(self.next);
            self.windows.insert(id, (spec, None));
            Ok(id)
        }

        fn present(
            &mut self,
            window: tinshell_app::WindowId,
            surface: &ImageSurface,
        ) -> Result<(), tinshell_app::HostError> {
            self.presented.push((
                window,
                u32::try_from(surface.width()).unwrap(),
                u32::try_from(surface.height()).unwrap(),
            ));
            Ok(())
        }

        fn set_input_region(
            &mut self,
            window: tinshell_app::WindowId,
            region: &tinshell_window::InputRegion,
        ) -> Result<(), tinshell_app::HostError> {
            let entry = self
                .windows
                .get_mut(&window)
                .ok_or(tinshell_app::HostError::UnknownWindow(window))?;
            entry.1 = Some(region.clone());
            Ok(())
        }

        fn set_keyboard_mode(
            &mut self,
            _window: tinshell_app::WindowId,
            _mode: KeyboardInteractivity,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_visible(
            &mut self,
            _window: tinshell_app::WindowId,
            _visible: bool,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn update_window_spec(
            &mut self,
            window: tinshell_app::WindowId,
            spec: &tinshell_window::WindowSpec,
        ) -> Result<bool, tinshell_app::HostError> {
            let entry = self
                .windows
                .get_mut(&window)
                .ok_or(tinshell_app::HostError::UnknownWindow(window))?;
            let (tinshell_window::WindowKind::Layer(old), tinshell_window::WindowKind::Layer(new)) =
                (&entry.0.kind, &spec.kind)
            else {
                return Ok(false);
            };
            if old.namespace != new.namespace
                || old.layer != new.layer
                || old.anchors != new.anchors
                || old.exclusive_zone != new.exclusive_zone
                || old.width != new.width
                || old.height != new.height
            {
                return Ok(false);
            }
            entry.0 = spec.clone();
            Ok(true)
        }

        fn destroy_window(
            &mut self,
            window: tinshell_app::WindowId,
        ) -> Result<(), tinshell_app::HostError> {
            self.windows
                .remove(&window)
                .ok_or(tinshell_app::HostError::UnknownWindow(window))?;
            self.destroyed.push(window);
            Ok(())
        }
    }

    #[test]
    fn popup_layer_stack_tracks_one_two_three_cards_and_removals_through_bridge() {
        let (env, dir) = test_env("popup-bridge-stack");
        let base = now_ms();
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
                .unwrap();
        app.popup_surface_width = 1440.0;
        app.popup_surface_height = 900.0;
        let mut presenter = RecordingPresenter::new();
        let mut bridge = tinshell_app::WindowBridge::new(1.0);
        let spacing = app.style().popup_spacing;

        let first =
            app.accept_notification(NotificationInput::new("chat", "one", "one line"), base);
        bridge.sync(&mut presenter, &app).unwrap();
        let first_window = presenter.configure_popups(&mut bridge, &mut app, 1440);
        assert_eq!(presenter.layer_height(first_window), 86);
        let region = presenter.windows[&first_window].1.clone().unwrap();
        let rect = region.rects()[0];
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (540, 8, 360, 78));
        assert_eq!(
            presenter.presented.last().copied(),
            Some((first_window, 1440, 86))
        );

        let mut action = NotificationInput::new("chat", "two", "line one\nline two");
        action.actions.push(NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        let second = app.accept_notification(action, base + 1);
        bridge.sync(&mut presenter, &app).unwrap();
        let second_window = bridge.window_id("popups").unwrap();
        assert_ne!(second_window, first_window);
        assert_eq!(presenter.destroyed, vec![first_window]);
        assert_eq!(presenter.layer_height(second_window), 225);
        presenter.configure_popups(&mut bridge, &mut app, 1440);
        assert_eq!(
            presenter.presented.last().copied(),
            Some((second_window, 1440, 225))
        );

        let mut critical = NotificationInput::new(
            "chat",
            "three",
            "A critical notice that stays until dismissed.",
        );
        critical
            .hints
            .insert("urgency".to_string(), HintValue::Byte(2));
        critical.actions.push(NotificationAction {
            id: "default".into(),
            label: "Open settings".into(),
        });
        let third = app.accept_notification(critical, base + 2);
        bridge.sync(&mut presenter, &app).unwrap();
        let third_window = bridge.window_id("popups").unwrap();
        assert_ne!(third_window, second_window);
        assert_eq!(presenter.layer_height(third_window), 332);
        let region = presenter.windows[&third_window].1.clone().unwrap();
        let rect = region.rects()[0];
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (540, 8, 360, 324)
        );
        presenter.configure_popups(&mut bridge, &mut app, 1440);
        assert_eq!(
            presenter.presented.last().copied(),
            Some((third_window, 1440, 332))
        );
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        let frame = app
            .popups
            .frame(&entries, &app.style(), base as u64 + 1_000, 1440.0);
        let heights: Vec<f64> = frame
            .cards
            .iter()
            .map(|card| card.layout.card.height)
            .collect();
        assert_eq!(heights, vec![99.0, 131.0, 70.0]);
        for index in 1..frame.cards.len() {
            let previous = frame.cards[index - 1].layout.card;
            let current = frame.cards[index].layout.card;
            assert_eq!(current.y, previous.bottom() + spacing);
        }

        assert!(app.dismiss(second.id));
        bridge.sync(&mut presenter, &app).unwrap();
        let during_exit_window = bridge.window_id("popups").unwrap();
        assert!(
            during_exit_window == third_window || presenter.destroyed.contains(&third_window),
            "window kept or recreated on layer shrink"
        );
        let during_exit_height = presenter.layer_height(during_exit_window);
        assert!((193..=332).contains(&during_exit_height));
        assert_eq!(app.popups.exiting_ids(), vec![second.id]);
        app.popups.tick(u64::MAX);
        bridge.sync(&mut presenter, &app).unwrap();
        let remaining_window = bridge.window_id("popups").unwrap();
        assert_eq!(presenter.layer_height(remaining_window), 193);
        presenter.configure_popups(&mut bridge, &mut app, 1440);
        assert_eq!(
            presenter.presented.last().copied(),
            Some((remaining_window, 1440, 193))
        );
        let entries: Vec<NotificationEntry> =
            app.store.popup_entries().into_iter().cloned().collect();
        let frame = app
            .popups
            .frame(&entries, &app.style(), base as u64 + 2_000, 1440.0);
        assert_eq!(frame.cards.len(), 2);
        assert_eq!(
            frame.cards[0].layout.card.y,
            crate::popups::POPUP_MARGIN_TOP
        );
        assert_eq!(
            frame.cards[1].layout.card.y,
            frame.cards[0].layout.card.bottom() + spacing
        );
        assert!(app.store.live_entry(first.id).is_some());
        assert!(app.store.live_entry(third.id).is_some());

        app.close_all();
        bridge.sync(&mut presenter, &app).unwrap();
        let closing_window = bridge.window_id("popups").unwrap();
        assert!(
            closing_window == remaining_window || presenter.destroyed.contains(&remaining_window),
            "window kept or recreated while the stack closes"
        );
        assert!(presenter.layer_height(closing_window) <= 193);
        app.popups.tick(u64::MAX);
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(bridge.window_id("popups").is_none());
        assert!(presenter.destroyed.contains(&closing_window));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn centre_touch_taps_controls_and_drags_the_history_list() {
        let (env, dir) = test_env("centre-touch");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        for index in 0..14 {
            app.accept_notification(
                NotificationInput::new("chat", format!("row {index}"), "body"),
                1_000 + i64::from(index) * 100,
            );
        }
        app.show_centre();
        let window = tinshell_app::WindowId(1);
        let (dnd_x, dnd_y) = app.centre.scene_point(434.0, 34.0);
        app.window_event(
            "centre",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Down,
                id: 1,
                x: dnd_x,
                y: dnd_y,
            },
        );
        app.window_event(
            "centre",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Up,
                id: 1,
                x: dnd_x,
                y: dnd_y,
            },
        );
        assert!(app.dnd());
        assert!(app.centre.scroll.max_offset() > 0.0);
        let before = app.centre.scroll.offset;
        let vp = app.centre.viewport;
        let x = vp.x + vp.width / 2.0;
        let y = vp.y + vp.height - 20.0;
        app.window_event(
            "centre",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Down,
                id: 2,
                x,
                y,
            },
        );
        app.window_event(
            "centre",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Motion,
                id: 2,
                x,
                y: y - 120.0,
            },
        );
        app.window_event(
            "centre",
            &WindowEvent::Touch {
                window,
                phase: tinshell_app::TouchPhase::Up,
                id: 2,
                x,
                y: y - 120.0,
            },
        );
        assert!(app.centre.scroll.offset > before);
        assert!(app.centre_visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn centre_pointer_events_use_the_v1_scene_hit_map() {
        let (env, dir) = test_env("centre-pointer");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let mut first = NotificationInput::new("chat", "one", "body");
        first.actions.push(NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        app.accept_notification(first, 1_000);
        app.accept_notification(NotificationInput::new("chat", "two", "body"), 2_000);
        app.show_centre();
        let bindings = app.window_bindings();
        let centre = bindings.iter().find(|b| b.key == "centre").unwrap();
        let tinshell_window::WindowKind::Layer(layer) = &centre.spec.kind else {
            panic!("expected layer window");
        };
        assert_eq!(
            (layer.width, layer.height),
            (
                tinshell_window::SurfaceDimension::Px(500),
                tinshell_window::SurfaceDimension::Px(app.centre.panel.height as u32)
            )
        );
        let window = tinshell_app::WindowId(1);
        let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
            window,
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        let (dnd_x, dnd_y) = app.centre.scene_point(434.0, 34.0);
        app.window_event("centre", &pointer(PointerKind::Motion, dnd_x, dnd_y));
        assert_eq!(
            app.centre.hovered_hit,
            Some(crate::centre::CentreHit::DndToggle)
        );
        app.window_event("centre", &pointer(PointerKind::Press(0x110), dnd_x, dnd_y));
        assert!(app.dnd());
        let (hx, hy) = app.centre.scene_point(100.0, 80.0);
        app.window_event("centre", &pointer(PointerKind::Press(0x110), hx, hy));
        assert!(app.centre.expanded_key.is_none());
        app.window_event("centre", &pointer(PointerKind::Press(0x110), hx, hy));
        assert_eq!(app.centre.expanded_key.as_deref(), Some("chat"));
        let (action_x, action_y) = app.centre.scene_point(80.0, 200.0);
        app.window_event("centre", &pointer(PointerKind::Motion, action_x, action_y));
        assert!(matches!(
            app.centre.hovered_hit,
            Some(crate::centre::CentreHit::Action { index: 0, .. })
                | Some(crate::centre::CentreHit::Card { .. })
        ));
        let before = app.store.history().len();
        let (close_x, close_y) = app.centre.scene_point(467.0, 118.0);
        app.window_event(
            "centre",
            &pointer(PointerKind::Press(0x110), close_x, close_y),
        );
        assert_eq!(app.store.history().len(), before - 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn private_bus_answers_capabilities_notify_and_close_signal_through_poll_daemon() {
        use crate::daemon::{CAPABILITIES, NOTIFICATIONS_INTERFACE, NOTIFICATIONS_PATH};
        use std::time::{Duration, Instant};
        use tinshell_services::dbus::{
            DbusValue, HEADER_MEMBER, HEADER_REPLY_SERIAL, Message, NameOwner, SessionBus,
            TYPE_METHOD_RETURN, TYPE_SIGNAL,
        };

        fn read_reply(client: &mut SessionBus, serial: u32) -> Message {
            loop {
                let message = client
                    .read_message()
                    .unwrap()
                    .expect("reply before read timeout");
                if message.header_u32(HEADER_REPLY_SERIAL) == Some(serial) {
                    return message;
                }
            }
        }

        fn notify_values() -> Vec<DbusValue> {
            vec![
                DbusValue::String("fixture-app".into()),
                DbusValue::UInt32(0),
                DbusValue::String(String::new()),
                DbusValue::String("E2E summary".into()),
                DbusValue::String("E2E body".into()),
                DbusValue::Array(Vec::new()),
                DbusValue::Dict(Vec::new()),
                DbusValue::Int32(-1),
            ]
        }

        let bus = PrivateBus::start("e2e");
        let (env, dir) = test_env("dbus-e2e");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let bus_name = app.daemon_bus_name().to_string();
        assert!(bus_name.starts_with("org.tinshell.v2dev."));
        let mut server = SessionBus::connect_address(&bus.address).unwrap();
        assert!(matches!(
            server.request_name(&bus_name).unwrap(),
            NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
        ));
        app.daemon_bus = Some(server);

        let (phase_one_tx, phase_one_rx) = std::sync::mpsc::channel();
        let (continue_tx, continue_rx) = std::sync::mpsc::channel::<()>();
        let address = bus.address.clone();
        let destination = bus_name.clone();
        let client = std::thread::spawn(move || {
            let mut client = SessionBus::connect_address(&address).unwrap();
            client.set_read_timeout(Duration::from_secs(5));
            let add_match = Message::method_call(
                1,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "AddMatch",
                "s",
                &[DbusValue::String(format!(
                    "type='signal',interface='{NOTIFICATIONS_INTERFACE}',path='{NOTIFICATIONS_PATH}'"
                ))],
            )
            .unwrap();
            client.call(&add_match).unwrap();
            let capabilities = Message::method_call(
                2,
                &destination,
                NOTIFICATIONS_PATH,
                NOTIFICATIONS_INTERFACE,
                "GetCapabilities",
                "",
                &[],
            )
            .unwrap();
            let notify = Message::method_call(
                3,
                &destination,
                NOTIFICATIONS_PATH,
                NOTIFICATIONS_INTERFACE,
                "Notify",
                "susssasa{sv}i",
                &notify_values(),
            )
            .unwrap();
            client.write_message(&capabilities).unwrap();
            client.write_message(&notify).unwrap();
            let capabilities_reply = read_reply(&mut client, 2);
            assert_eq!(capabilities_reply.msg_type, TYPE_METHOD_RETURN);
            assert_eq!(
                capabilities_reply.body_values().unwrap(),
                vec![DbusValue::Array(
                    CAPABILITIES
                        .iter()
                        .map(|capability| DbusValue::String((*capability).into()))
                        .collect()
                )]
            );
            let notify_reply = read_reply(&mut client, 3);
            assert_eq!(notify_reply.msg_type, TYPE_METHOD_RETURN);
            assert_eq!(
                notify_reply.body_values().unwrap(),
                vec![DbusValue::UInt32(1)]
            );
            phase_one_tx.send(()).unwrap();
            continue_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let close = Message::method_call(
                4,
                &destination,
                NOTIFICATIONS_PATH,
                NOTIFICATIONS_INTERFACE,
                "CloseNotification",
                "u",
                &[DbusValue::UInt32(1)],
            )
            .unwrap();
            client.write_message(&close).unwrap();
            let close_reply = read_reply(&mut client, 4);
            assert_eq!(close_reply.msg_type, TYPE_METHOD_RETURN);
            assert!(close_reply.body_values().unwrap().is_empty());
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let message = client
                    .read_message()
                    .unwrap()
                    .expect("NotificationClosed signal before read timeout");
                if message.msg_type == TYPE_SIGNAL
                    && message.header_string(HEADER_MEMBER) == Some("NotificationClosed")
                {
                    assert_eq!(
                        message.body_values().unwrap(),
                        vec![DbusValue::UInt32(1), DbusValue::UInt32(3)]
                    );
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "NotificationClosed signal did not arrive"
                );
            }
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut handled = false;
        let mut phase_one_done = false;
        while Instant::now() < deadline && !phase_one_done {
            if app.poll_daemon(0).unwrap() {
                handled = true;
            }
            match phase_one_rx.try_recv() {
                Ok(()) => phase_one_done = true,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        if !phase_one_done {
            let _ = continue_tx.send(());
            let _ = client.join();
            panic!("notification daemon did not answer GetCapabilities and Notify");
        }
        assert!(handled);
        let entry = app.store.live_entry(1).expect("live notification");
        assert_eq!(entry.summary, "E2E summary");
        assert_eq!(app.store.popup_ids(), &[1]);
        assert_eq!(app.persistence.load().len(), 1);

        continue_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !client.is_finished() {
            let _ = app.poll_daemon(0).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            client.is_finished(),
            "CloseNotification exchange did not finish"
        );
        client.join().unwrap();
        assert!(app.store.live_entry(1).is_none());
        assert!(app.store.popup_ids().is_empty());
        assert_eq!(app.store.history().len(), 1);
        drop(bus);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn idle_service_has_no_poll_deadline_and_bus_call_wakes_it() {
        use crate::daemon::CAPABILITIES;
        use std::time::{Duration, Instant};
        use tinshell_services::dbus::{
            DbusValue, HEADER_REPLY_SERIAL, Message, NameOwner, SessionBus,
        };

        let bus = PrivateBus::start("wake");
        let (env, dir) = test_env("idle-wake");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let bus_name = app.daemon_bus_name().to_string();
        let mut server = SessionBus::connect_address(&bus.address).unwrap();
        assert!(matches!(
            server.request_name(&bus_name).unwrap(),
            NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
        ));
        app.daemon_bus = Some(server);
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        NotificationsApp::attach_service_hooks(&mut service);
        let control = service.runtime.control();
        service.state.attach_wake(control);
        let _ = service.poll(Some(Duration::ZERO)).unwrap();
        assert!(
            service.next_deadline_ms().is_none(),
            "idle notifications service kept a poll deadline"
        );

        let address = bus.address.clone();
        let destination = bus_name.clone();
        let client = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let mut client = SessionBus::connect_address(&address).unwrap();
            client.set_read_timeout(Duration::from_secs(2));
            let serial = client.allocate_serial();
            let message = Message::method_call(
                serial,
                &destination,
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "GetCapabilities",
                "",
                &[],
            )
            .unwrap();
            client.write_message(&message).unwrap();
            loop {
                let Some(reply) = client.read_message().unwrap() else {
                    panic!("capabilities reply timed out");
                };
                if reply.header_u32(HEADER_REPLY_SERIAL) == Some(serial) {
                    return reply.body_values().unwrap();
                }
            }
        });

        let started = Instant::now();
        let _ = service.poll(Some(Duration::from_secs(2))).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "bus call did not wake the idle service: {:?}",
            started.elapsed()
        );
        let _ = service.poll(Some(Duration::ZERO)).unwrap();
        let body = client.join().unwrap();
        assert_eq!(
            body,
            vec![DbusValue::Array(
                CAPABILITIES
                    .iter()
                    .map(|capability| DbusValue::String((*capability).into()))
                    .collect()
            )]
        );
        assert!(service.next_deadline_ms().is_none());
        drop(bus);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn private_bus_answers_gdbus_get_capabilities_notify_and_error_calls() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        use tinshell_services::dbus::{NameOwner, SessionBus};

        fn run_gdbus(
            app: &mut NotificationsApp,
            address: &str,
            destination: &str,
            method: &str,
            arguments: &[&str],
        ) -> std::process::Output {
            let mut command = Command::new("gdbus");
            command.args([
                "call",
                "--address",
                address,
                "--dest",
                destination,
                "--object-path",
                "/org/freedesktop/Notifications",
                "--method",
                method,
            ]);
            command.args(arguments);
            let mut child = command
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("gdbus starts");
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let _ = app.poll_daemon(0).unwrap();
                if child.try_wait().unwrap().is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("gdbus hung calling {method}");
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            child.wait_with_output().expect("gdbus output")
        }

        if Command::new("gdbus").arg("--version").output().is_err() {
            return;
        }
        let bus = PrivateBus::start("gdbus");
        let (env, dir) = test_env("gdbus-e2e");
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let bus_name = app.daemon_bus_name().to_string();
        assert!(bus_name.starts_with("org.tinshell.v2dev."));
        let mut server = SessionBus::connect_address(&bus.address).unwrap();
        assert!(matches!(
            server.request_name(&bus_name).unwrap(),
            NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
        ));
        app.daemon_bus = Some(server);

        let capabilities = run_gdbus(
            &mut app,
            &bus.address,
            &bus_name,
            "org.freedesktop.Notifications.GetCapabilities",
            &[],
        );
        assert!(
            capabilities.status.success(),
            "GetCapabilities stderr: {}",
            String::from_utf8_lossy(&capabilities.stderr)
        );
        let text = String::from_utf8_lossy(&capabilities.stdout);
        assert!(text.contains("action-icons"), "capabilities: {text}");
        assert!(text.contains("sound"), "capabilities: {text}");

        let notify = run_gdbus(
            &mut app,
            &bus.address,
            &bus_name,
            "org.freedesktop.Notifications.Notify",
            &[
                "'fixture-app'",
                "uint32 0",
                "''",
                "'GDBus summary'",
                "'GDBus body'",
                "@as []",
                "@a{sv} {}",
                "int32 -1",
            ],
        );
        assert!(
            notify.status.success(),
            "Notify stderr: {}",
            String::from_utf8_lossy(&notify.stderr)
        );
        assert!(
            String::from_utf8_lossy(&notify.stdout).contains("uint32 1"),
            "Notify output: {}",
            String::from_utf8_lossy(&notify.stdout)
        );
        let entry = app.store.live_entry(1).expect("live notification");
        assert_eq!(entry.summary, "GDBus summary");
        assert_eq!(app.store.popup_ids(), &[1]);
        assert_eq!(app.persistence.load().len(), 1);

        let error = run_gdbus(
            &mut app,
            &bus.address,
            &bus_name,
            "org.freedesktop.Notifications.NoSuchMethod",
            &[],
        );
        assert!(!error.status.success());
        assert!(
            String::from_utf8_lossy(&error.stderr).contains("UnknownMethod"),
            "error stderr: {}",
            String::from_utf8_lossy(&error.stderr)
        );
        drop(bus);
        let _ = std::fs::remove_dir_all(dir);
    }
}
