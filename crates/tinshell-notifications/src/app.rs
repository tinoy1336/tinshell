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
#[path = "app_tests.rs"]
mod tests;
