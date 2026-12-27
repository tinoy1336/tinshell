//! Keyboard application state, visibility rules, key actions and timers.

use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use cairo::ImageSurface;
use serde_json::Value;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, PointerKind, Service, ServiceHooks, TouchPhase,
    WindowApplication, WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::Point;
use tinshell_ui::{InputEvent, Key, Modifiers, PointerButton};

use crate::backend::{KeyBackend, YdotoolBackend};
use crate::commands;
use crate::config::{self, ShowMode};
use crate::geometry::{KeyTarget, KeyboardFrame, build_frame, effective_monitor_width};
use crate::input::{KeyboardInput, KeyboardInputEvent};
use crate::layout::{KeyAction, KeyDef, LayoutLayer};
use crate::render::KeyboardView;
use crate::repeat::{RepeatPhase, RepeatState};
use crate::state::{KeyboardState, Layout, adopt_layout};
use crate::style;
use crate::tablet::{TabletFallback, TabletOverride, TabletWatchdog};
use tinshell_applets::domains::events::WakeFlag;
use tinshell_applets::domains::tablet::{TabletSubscription, subscribe_tablet_helper};

/// Failure of a probe command.
const HYPRCTL_TIMEOUT_MS: u64 = 3_000;

/// Monitor information read from the compositor.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    pub width: f64,
    pub height: f64,
    pub transform: i64,
    pub scale: f64,
}

/// Focused window information read from the compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveWindowInfo {
    pub fullscreen: bool,
    pub class: String,
}

/// Read access to Hyprland monitor and focused-window state.
pub trait WindowProbe {
    fn monitors(&mut self) -> Vec<MonitorInfo>;
    fn active_window(&mut self) -> Option<ActiveWindowInfo>;
}

/// Production probe using `hyprctl -j`.
#[derive(Debug, Default)]
pub struct HyprctlProbe;

impl WindowProbe for HyprctlProbe {
    fn monitors(&mut self) -> Vec<MonitorInfo> {
        let Some(value) = hyprctl_json("monitors") else {
            return Vec::new();
        };
        let Some(items) = value.as_array() else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| {
                let object = item.as_object()?;
                Some(MonitorInfo {
                    width: object.get("width").and_then(Value::as_f64).unwrap_or(0.0),
                    height: object.get("height").and_then(Value::as_f64).unwrap_or(0.0),
                    transform: object
                        .get("transform")
                        .and_then(Value::as_f64)
                        .map(|value| value as i64)
                        .unwrap_or(0),
                    scale: object
                        .get("scale")
                        .and_then(Value::as_f64)
                        .filter(|value| *value > 0.0)
                        .unwrap_or(1.0),
                })
            })
            .collect()
    }

    fn active_window(&mut self) -> Option<ActiveWindowInfo> {
        let value = hyprctl_json("activewindow")?;
        if !value.is_object() {
            return None;
        }
        Some(ActiveWindowInfo {
            fullscreen: value.get("fullscreen").and_then(Value::as_bool) == Some(true),
            class: value
                .get("class")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }
}

fn hyprctl_json(subcommand: &str) -> Option<Value> {
    let mut child = Command::new("hyprctl")
        .arg("-j")
        .arg(subcommand)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(HYPRCTL_TIMEOUT_MS);
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// One keyboard app instance.
pub struct KeyboardApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: KeyboardState,
    pub enabled: bool,
    pub visible: bool,
    pub shift: bool,
    pub caps: bool,
    pub symbols: bool,
    pub emoji: bool,
    pub layout: Layout,
    pub monitor_width: f64,
    pub text_focused: bool,
    pub fullscreen_now: bool,
    pub now_ms: u64,
    pub repeat: RepeatState,
    pub tablet: TabletWatchdog,
    started: bool,
    input: KeyboardInput,
    backend: Box<dyn KeyBackend>,
    probe: Box<dyn WindowProbe>,
    tablet_edges: Rc<RefCell<Vec<bool>>>,
    tablet_lines_tx: Sender<String>,
    tablet_lines_rx: Receiver<String>,
    tablet_subscription: Option<TabletSubscription>,
    tablet_stream_started: bool,
    tablet_wake: WakeFlag,
    monitor_poll_deadline: Option<u64>,
    fullscreen_deadline: Option<u64>,
    auto_show_deadline: Option<u64>,
    window_width: f64,
    surface_height: f64,
    configured_frame_height: f64,
}

impl KeyboardApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        Self::mount_with(
            env,
            args,
            Box::new(YdotoolBackend::new()),
            Box::new(HyprctlProbe),
        )
    }

    pub fn mount_with(
        env: AppEnv,
        args: &[String],
        backend: Box<dyn KeyBackend>,
        probe: Box<dyn WindowProbe>,
    ) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "keyboard accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let mut config = config::open(&env.paths);
        let enabled = config::enabled(&config);
        let mut state = KeyboardState::open(&env.paths);
        let layout = if enabled {
            adopt_layout(&mut config, &mut state)
        } else {
            Layout::Standard
        };
        let tablet_edges = Rc::new(RefCell::new(Vec::new()));
        let (tablet_lines_tx, tablet_lines_rx) = channel();
        let mut app = Self {
            env,
            config,
            state,
            enabled,
            visible: false,
            shift: false,
            caps: false,
            symbols: false,
            emoji: false,
            layout,
            monitor_width: 0.0,
            text_focused: false,
            fullscreen_now: false,
            now_ms: 0,
            repeat: RepeatState::new(),
            tablet: TabletWatchdog::new(TabletFallback::NeverEnter),
            started: false,
            input: KeyboardInput::new(),
            backend,
            probe,
            tablet_edges,
            tablet_lines_tx,
            tablet_lines_rx,
            tablet_subscription: None,
            tablet_stream_started: false,
            tablet_wake: WakeFlag::new(),
            monitor_poll_deadline: None,
            fullscreen_deadline: None,
            auto_show_deadline: None,
            window_width: 0.0,
            surface_height: 0.0,
            configured_frame_height: 0.0,
        };
        if app.enabled {
            let queue = Rc::clone(&app.tablet_edges);
            let _ = app.tablet.subscribe(move |value| {
                queue.borrow_mut().push(value);
            });
            app.drain_tablet_edges();
        }
        Ok(app)
    }

    /// Mount sequence for an enabled app: start the input daemon, read the
    /// monitor width and apply the initial tablet state.
    pub fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        if !self.enabled {
            return;
        }
        self.backend.ensure_daemon();
        self.refresh_monitor_width();
        self.drain_tablet_edges();
    }

    /// Run the startup sequence once, so a hosted service reads the monitor
    /// and ensures its input daemon without a separate caller.
    pub fn ensure_started(&mut self) {
        if self.enabled && !self.started {
            self.start();
        }
    }

    /// Install the host wake notifier for tablet helper lines.
    pub fn attach_wake_notifier(
        &mut self,
        notifier: tinshell_applets::domains::events::WakeNotifier,
    ) {
        self.tablet_wake.attach_notifier(notifier);
    }

    /// Start the long-lived poll helper that feeds tablet readings.
    pub fn start_tablet_watchdog(&mut self) -> bool {
        if !self.enabled || self.tablet_subscription.is_some() {
            return self.tablet_subscription.is_some();
        }
        self.tablet_stream_started = true;
        let sender = self.tablet_lines_tx.clone();
        let wake = self.tablet_wake.clone();
        self.tablet_subscription = Some(subscribe_tablet_helper(move |reading| {
            if sender.send(tablet_line_from_reading(&reading)).is_ok() {
                wake.signal();
            }
        }));
        true
    }

    /// Stop repeat and release the shared tablet helper subscription.
    pub fn shutdown(&mut self) {
        self.stop_repeat();
        self.tablet_subscription = None;
        self.tablet_stream_started = false;
        self.monitor_poll_deadline = None;
        self.fullscreen_deadline = None;
        self.auto_show_deadline = None;
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("keyboard");
        if !self.enabled {
            registry.register(&[], disabled_stub);
            return registry;
        }
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn show_mode(&self) -> &'static str {
        config::show_mode(&self.config).as_str()
    }

    /// Current layout name.
    pub fn get_layout(&self) -> &'static str {
        self.layout.as_str()
    }

    /// Layout state mirrored from the state store.
    pub fn rebuild(&mut self) {
        self.layout = self.state.layout();
    }

    /// Read the monitor width and rebuild when it changed.
    pub fn refresh_monitor_width(&mut self) {
        let Some(monitor) = self.probe.monitors().into_iter().next() else {
            return;
        };
        let Some(effective) = effective_monitor_width(
            monitor.width,
            monitor.height,
            monitor.transform,
            monitor.scale,
        ) else {
            return;
        };
        if effective != self.monitor_width {
            self.monitor_width = effective;
            self.rebuild();
        }
    }

    /// Set the active layout from its name.
    pub fn set_layout(&mut self, name: &str) -> Result<String, String> {
        let Some(layout) = Layout::parse(name) else {
            return Err(format!(
                "unknown layout '{name}' ({})",
                crate::layout::layout_names().join("|")
            ));
        };
        let _ = self.state.set_layout(layout);
        self.layout = layout;
        self.rebuild();
        Ok(format!("layout={name}"))
    }

    /// Cycle to the next layout in name order.
    pub fn next_layout(&mut self) -> String {
        let names = crate::layout::layout_names();
        let current = self.layout.as_str();
        let index = names.iter().position(|name| *name == current).unwrap_or(0);
        let next = names[(index + 1) % names.len()];
        if let Some(layout) = Layout::parse(next) {
            let _ = self.state.set_layout(layout);
            self.layout = layout;
        }
        self.rebuild();
        format!("layout={next}")
    }

    /// Persist the show policy and apply it immediately.
    pub fn set_show_mode(&mut self, mode: &str) -> Result<String, String> {
        let Some(mode) = ShowMode::parse(mode) else {
            return Err(format!("unknown showMode '{mode}' (auto|show|hide)"));
        };
        config::set_show_mode(&mut self.config, mode).map_err(|error| error.to_string())?;
        self.apply_show_mode();
        Ok(format!("showMode={}", mode.as_str()))
    }

    /// Apply the current show policy.
    pub fn apply_show_mode(&mut self) {
        match config::show_mode(&self.config) {
            ShowMode::Show => {
                self.disarm_auto_show_check();
                self.show_keyboard();
            }
            ShowMode::Hide => {
                self.disarm_auto_show_check();
                self.hide_keyboard();
            }
            ShowMode::Auto => {
                if self.tablet.effective_tablet() && self.text_app_focused() {
                    self.show_keyboard();
                } else {
                    self.hide_keyboard();
                }
                self.arm_auto_show_check();
            }
        }
    }

    pub fn show_keyboard(&mut self) {
        if self.visible {
            return;
        }
        self.visible = true;
        self.refresh_monitor_width();
        self.start_monitor_poll();
        self.arm_fullscreen_check();
    }

    pub fn hide_keyboard(&mut self) {
        self.stop_repeat();
        self.stop_monitor_poll();
        if !self.visible {
            return;
        }
        self.visible = false;
        self.disarm_fullscreen_check();
    }

    pub fn toggle(&mut self) {
        if self.visible {
            self.hide_keyboard();
        } else {
            self.show_keyboard();
        }
    }

    /// Status line reported by `keyboard status`.
    pub fn status(&self) -> String {
        format!(
            "layout={} showMode={} visible={} shift={} caps={} symbols={}",
            self.layout.as_str(),
            self.show_mode(),
            self.visible,
            self.shift,
            self.caps,
            self.symbols
        )
    }

    /// Repeat introspection line.
    pub fn repeat_info(&self) -> String {
        let phase = self.repeat.phase();
        let keysym = self.repeat.keysym().unwrap_or("none");
        format!(
            "phase={} keysym={} delayMs={} rateHz={}",
            phase.as_str(),
            keysym,
            config_number_text(&self.config, "repeat.delayMs", "400"),
            config_number_text(&self.config, "repeat.rateHz", "30")
        )
    }

    /// Tablet introspection line.
    pub fn tablet_info(&self) -> String {
        let state = self.tablet.state();
        format!(
            "override={} switch={} tilted={} tablet={}",
            state.override_value.as_str(),
            state.switch,
            state.tilted,
            if self.tablet.effective_tablet() {
                "yes"
            } else {
                "no"
            }
        )
    }

    /// Set the tablet override value.
    pub fn set_tablet_override(&mut self, raw: &str) -> Result<(), String> {
        let Some(value) = TabletOverride::parse(raw) else {
            return Err("usage tablet set <on|off|auto>".to_string());
        };
        self.tablet.set_override(self.now_ms, value);
        self.drain_tablet_edges();
        Ok(())
    }

    /// Dynamic stylesheet dump.
    pub fn debug_css(&self) -> String {
        style::dynamic_css(&self.config)
    }

    /// Widget-tree dump for diagnostics.
    pub fn debug_tree(&self) -> String {
        let width = if self.monitor_width > 0.0 {
            self.monitor_width
        } else {
            0.0
        };
        let Some(frame) = self.frame(width) else {
            return "root=null".to_string();
        };
        let mut parts = vec![format!(
            "root children={} | root parent=NONE | root visible={} | root alloc={}x{}@0,0 | win=set win.child=set win.alloc={}x{}@0,0 win.mapped={} win.visible={}",
            frame.rows.len(),
            self.visible,
            frame.width,
            frame.height,
            frame.width,
            frame.height,
            self.visible,
            self.visible
        )];
        for (index, row) in frame.rows.iter().enumerate() {
            let key_count = frame.keys.iter().filter(|key| key.row == index).count();
            if row.split {
                let spacer = row
                    .spacer
                    .and_then(|id| frame.spacers.iter().find(|spacer| spacer.id == id));
                let left_count = spacer
                    .map(|spacer| {
                        frame
                            .keys
                            .iter()
                            .filter(|key| key.row == index && key.rect.right() < spacer.rect.x)
                            .count()
                    })
                    .unwrap_or(key_count);
                let right_count = key_count.saturating_sub(left_count);
                parts.push(format!(
                    "row{index} [g()[{left_count}] | g()[0] | g()[{right_count}]]"
                ));
            } else {
                parts.push(format!("row{index} [g()[{key_count}]]"));
            }
        }
        parts.join(" | ")
    }

    /// Frame geometry for a logical width.
    pub fn frame(&self, width: f64) -> Option<KeyboardFrame> {
        build_frame(
            self.layout.as_str(),
            LayoutLayer::from_state(self.symbols, self.emoji),
            width,
            self.monitor_width,
            config::key_scale(&self.config),
        )
    }

    /// Render state for the current app state at `width`.
    pub fn render_view(&self, width: f64) -> KeyboardView {
        KeyboardView {
            layout_name: self.layout.as_str().to_string(),
            symbols: self.symbols,
            emoji: self.emoji,
            shift: self.shift,
            caps: self.caps,
            width,
            monitor_width: self.monitor_width,
            key_scale: config::key_scale(&self.config),
            hovered: self.input.hovered(),
            pressed: self.input.pressed_widgets(),
            repeat_active: self.repeat.phase() != RepeatPhase::None,
        }
    }

    /// Resolve the keysym a key sends under the current modifiers.
    pub fn resolve_keysym(&self, key: &KeyDef) -> Option<String> {
        let keysym = key.keysym.as_deref()?;
        let shifted = self.shift || self.caps;
        if shifted && let Some(shift_keysym) = key.shift_keysym.as_deref().filter(|s| !s.is_empty())
        {
            return Some(shift_keysym.to_string());
        }
        if shifted && keysym.len() == 1 {
            let ch = keysym.chars().next().unwrap();
            if ch.is_ascii_lowercase() {
                return Some(ch.to_ascii_uppercase().to_string());
            }
        }
        Some(keysym.to_string())
    }

    /// Run the press action of one key.
    pub fn press_key(&mut self, key: &KeyDef) {
        if let Some(text) = key.text.as_deref().filter(|text| !text.is_empty()) {
            self.backend.send_text(text);
            return;
        }
        if let Some(action) = key.action {
            self.do_action(action);
            if key.repeat
                && let Some(keysym) = action.keysym()
            {
                self.start_repeat(keysym);
            }
            return;
        }
        let Some(keysym) = self.resolve_keysym(key) else {
            return;
        };
        self.backend.send_key(&keysym);
        if matches!(keysym.as_str(), "period" | "comma" | "question" | "exclam") {
            self.backend.send_key("space");
        }
        if self.shift && !self.caps {
            self.shift = false;
        }
        if key.repeat {
            self.start_repeat(&keysym);
        }
    }

    /// Stop repeat, as every non-swipe key release does.
    pub fn release_key(&mut self) {
        self.stop_repeat();
    }

    /// Send a swipe symbol without modifier or auto-space handling.
    pub fn swipe_key(&mut self, keysym: &str) {
        self.backend.send_key(keysym);
    }

    /// Tap the centre gutter and send space.
    pub fn gap_tap(&mut self) {
        self.backend.send_key("space");
    }

    /// Deliver one checked key for the debug command.
    pub fn send_key_checked(&mut self, keysym: &str) -> bool {
        self.backend.send_key_checked(keysym)
    }

    /// Route one shared UI input event and execute its keyboard actions.
    pub fn handle_input_event(
        &mut self,
        event: &InputEvent,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let events = self.input.handle_event(event, frame);
        self.apply_input_events(&events, frame);
        events
    }

    /// Touch contact down.
    pub fn touch_down(
        &mut self,
        contact: u64,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let events = self.input.touch_down(contact, point, frame);
        self.apply_input_events(&events, frame);
        events
    }

    /// Touch contact motion.
    pub fn touch_move(
        &mut self,
        contact: u64,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let events = self.input.touch_move(contact, point, frame);
        self.apply_input_events(&events, frame);
        events
    }

    /// Touch contact up.
    pub fn touch_up(
        &mut self,
        contact: u64,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let events = self.input.touch_up(contact, point, frame);
        self.apply_input_events(&events, frame);
        events
    }

    /// Touch contact cancelled by the compositor.
    pub fn touch_cancel(&mut self, contact: u64, frame: &KeyboardFrame) -> Vec<KeyboardInputEvent> {
        let events = self.input.touch_cancel(contact);
        self.apply_input_events(&events, frame);
        events
    }

    /// Attach tablet stream polling and timer ticking to a service loop.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(Self::service_hooks());
    }

    /// Build service hooks for tick(now_ms), tablet lines and timer deadlines.
    /// Tablet lines wake the host through the attached notifier; idle waits
    /// are bounded only by active timers.
    pub fn service_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_poll(|app: &mut KeyboardApp| {
                app.ensure_started();
                app.ensure_tablet_stream();
                app.poll_tablet_stream();
            })
            .with_deadline(|app| app.next_deadline())
            .with_tick(|app, now_ms| app.tick(now_ms))
    }

    /// Start the tablet helper at most once when the app is enabled.
    fn ensure_tablet_stream(&mut self) {
        if !self.enabled || self.tablet_stream_started {
            return;
        }
        let _ = self.start_tablet_watchdog();
    }

    /// Drain helper lines waiting in the tablet stream.
    pub fn poll_tablet_stream(&mut self) {
        let lines: Vec<String> = self.tablet_lines_rx.try_iter().collect();
        for line in lines {
            if self.tablet.apply_line(self.now_ms, &line) {
                self.drain_tablet_edges();
            }
        }
    }

    /// Route pointer, touch and key window events to the key surface.
    pub fn handle_window_event(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if *width > 0 {
                    self.window_width = f64::from(*width);
                }
                if *height > 0 {
                    self.surface_height = f64::from(*height);
                }
                self.configured_frame_height = self
                    .frame(self.surface_width())
                    .map(|frame| frame.height)
                    .unwrap_or(0.0);
                true
            }
            WindowEvent::Pointer {
                kind, source, x, y, ..
            } => {
                let Some(frame) = self.frame(self.surface_width()) else {
                    return false;
                };
                let source = match source {
                    tinshell_app::InputSource::Pointer => tinshell_ui::InputSource::Pointer,
                    tinshell_app::InputSource::Touch => tinshell_ui::InputSource::Touch,
                };
                let offset = self.panel_offset(&frame);
                let point = Point::new(*x, *y - offset);
                let event = match kind {
                    PointerKind::Motion | PointerKind::Enter => {
                        InputEvent::PointerMove { point, source }
                    }
                    PointerKind::Press(button) => InputEvent::PointerDown {
                        point,
                        button: pointer_button(*button),
                        source,
                    },
                    PointerKind::Release(button) => InputEvent::PointerUp {
                        point,
                        button: pointer_button(*button),
                        source,
                    },
                    PointerKind::Leave => InputEvent::PointerLeave { source },
                    PointerKind::Axis { .. } | PointerKind::ScrollAxis { .. } => return false,
                };
                self.handle_input_event(&event, &frame);
                true
            }
            WindowEvent::Touch {
                phase, id, x, y, ..
            } => {
                if *id < 0 {
                    return false;
                }
                let Some(frame) = self.frame(self.surface_width()) else {
                    return false;
                };
                let contact = *id as u64;
                let offset = self.panel_offset(&frame);
                let point = Point::new(*x, *y - offset);
                match phase {
                    TouchPhase::Down => {
                        self.touch_down(contact, point, &frame);
                    }
                    TouchPhase::Motion => {
                        self.touch_move(contact, point, &frame);
                    }
                    TouchPhase::Up => {
                        self.touch_up(contact, point, &frame);
                    }
                    TouchPhase::Cancel => {
                        self.touch_cancel(contact, &frame);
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
                let Some(key) = key_from_window_event(*keysym, utf8.as_deref()) else {
                    return false;
                };
                let Some(frame) = self.frame(self.surface_width()) else {
                    return false;
                };
                let modifiers = Modifiers {
                    shift: modifiers.shift,
                    ctrl: modifiers.ctrl,
                    alt: modifiers.alt,
                    super_key: modifiers.super_key,
                };
                self.handle_input_event(
                    &InputEvent::Key {
                        key,
                        modifiers,
                        pressed: *pressed,
                    },
                    &frame,
                );
                true
            }
            _ => false,
        }
    }

    fn surface_width(&self) -> f64 {
        if self.window_width > 0.0 {
            self.window_width
        } else {
            self.monitor_width
        }
    }

    fn panel_offset(&self, frame: &KeyboardFrame) -> f64 {
        if self.surface_height > frame.height {
            self.surface_height - frame.height
        } else {
            0.0
        }
    }

    fn apply_input_events(&mut self, events: &[KeyboardInputEvent], frame: &KeyboardFrame) {
        for event in events {
            match event {
                KeyboardInputEvent::KeyActivate {
                    target: KeyTarget::Key(index),
                    ..
                } => {
                    if let Some(placement) = frame.keys.get(*index) {
                        let key = placement.key.clone();
                        self.press_key(&key);
                    }
                }
                KeyboardInputEvent::KeyActivate { .. } => {}
                KeyboardInputEvent::KeyRelease { .. } => self.release_key(),
                KeyboardInputEvent::Swipe { keysym, .. } => self.swipe_key(keysym),
                KeyboardInputEvent::GapTap => self.gap_tap(),
            }
        }
    }

    fn do_action(&mut self, action: KeyAction) {
        match action {
            KeyAction::Space => self.backend.send_key("space"),
            KeyAction::Backspace => self.backend.send_key("BackSpace"),
            KeyAction::Enter => self.backend.send_key("Return"),
            KeyAction::Tab => self.backend.send_key("Tab"),
            KeyAction::Caps => {
                self.caps = !self.caps;
                self.shift = false;
            }
            KeyAction::Shift => {
                self.shift = !self.shift;
                self.caps = false;
            }
            KeyAction::Symbols => {
                self.symbols = !self.symbols;
                self.emoji = false;
                self.rebuild();
            }
            KeyAction::Layout => {
                let _ = self.next_layout();
            }
            KeyAction::Hide => self.hide_keyboard(),
            KeyAction::Emoji => {
                self.emoji = !self.emoji;
                self.symbols = false;
                self.rebuild();
            }
            KeyAction::Letters => {
                self.symbols = false;
                self.emoji = false;
                self.rebuild();
            }
            KeyAction::Gap => {}
        }
    }

    fn start_repeat(&mut self, keysym: &str) {
        let delay = config::repeat_delay_ms(&self.config);
        let rate = config::repeat_rate_hz(&self.config);
        self.repeat.start(keysym, self.now_ms, delay, rate);
    }

    fn stop_repeat(&mut self) {
        self.repeat.stop();
    }

    fn start_monitor_poll(&mut self) {
        if self.monitor_poll_deadline.is_none() {
            self.monitor_poll_deadline = Some(self.now_ms.saturating_add(2_000));
        }
    }

    fn stop_monitor_poll(&mut self) {
        self.monitor_poll_deadline = None;
    }

    fn arm_fullscreen_check(&mut self) {
        if self.fullscreen_deadline.is_none() {
            self.fullscreen_deadline = Some(self.now_ms.saturating_add(1_000));
        }
    }

    fn disarm_fullscreen_check(&mut self) {
        self.fullscreen_deadline = None;
    }

    fn arm_auto_show_check(&mut self) {
        if self.auto_show_deadline.is_none() {
            self.auto_show_deadline = Some(self.now_ms.saturating_add(1_000));
        }
    }

    fn disarm_auto_show_check(&mut self) {
        self.auto_show_deadline = None;
    }

    fn refresh_text_focus(&mut self) -> bool {
        let active = self.probe.active_window();
        self.fullscreen_now = active
            .as_ref()
            .map(|window| window.fullscreen)
            .unwrap_or(false);
        let class = active
            .as_ref()
            .map(|window| window.class.trim().to_lowercase())
            .unwrap_or_default();
        let apps: Vec<String> = config::auto_text_apps(&self.config)
            .iter()
            .map(|app| app.trim().to_lowercase())
            .collect();
        self.text_focused = !class.is_empty() && apps.contains(&class);
        self.text_app_focused()
    }

    fn text_app_focused(&self) -> bool {
        self.text_focused && !self.fullscreen_now
    }

    fn drain_tablet_edges(&mut self) {
        let edges: Vec<bool> = {
            let mut queue = self.tablet_edges.borrow_mut();
            queue.drain(..).collect()
        };
        for tablet in edges {
            self.handle_tablet_edge(tablet);
        }
    }

    fn handle_tablet_edge(&mut self, tablet: bool) {
        if !tablet {
            self.disarm_auto_show_check();
            self.hide_keyboard();
            return;
        }
        match config::show_mode(&self.config) {
            ShowMode::Hide => self.hide_keyboard(),
            ShowMode::Show => self.show_keyboard(),
            ShowMode::Auto => {
                if self.refresh_text_focus() {
                    self.show_keyboard();
                } else {
                    self.hide_keyboard();
                }
                self.arm_auto_show_check();
            }
        }
    }

    /// Feed one tablet helper line at the current timestamp.
    pub fn feed_tablet_line(&mut self, line: &str) -> bool {
        let applied = self.tablet.apply_line(self.now_ms, line);
        if applied {
            self.drain_tablet_edges();
        }
        applied
    }

    /// Feed a parsed tablet reading at the current timestamp.
    pub fn apply_tablet_state(&mut self, sw: bool, trusted: bool, tilted: bool, lu: bool) {
        self.tablet
            .apply_state(self.now_ms, sw, trusted, tilted, lu);
        self.drain_tablet_edges();
    }

    /// Earliest pending timer deadline across repeat, tablet and poll timers.
    pub fn next_deadline(&self) -> Option<u64> {
        [
            self.repeat.deadline(),
            self.tablet.next_deadline(),
            self.monitor_poll_deadline,
            self.fullscreen_deadline,
            self.auto_show_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Advance timers and watchers to `now_ms`.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.poll_tablet_stream();

        self.tablet.tick(now_ms);
        self.drain_tablet_edges();

        if let Some(keysym) = self.repeat.tick(now_ms) {
            self.backend.send_key(&keysym);
        }

        if let Some(deadline) = self.monitor_poll_deadline
            && now_ms >= deadline
        {
            if self.visible {
                self.refresh_monitor_width();
                self.monitor_poll_deadline = Some(now_ms.saturating_add(2_000));
            } else {
                self.monitor_poll_deadline = None;
            }
        }

        if let Some(deadline) = self.fullscreen_deadline
            && now_ms >= deadline
        {
            if !self.visible {
                self.fullscreen_deadline = None;
            } else {
                let fullscreen = self
                    .probe
                    .active_window()
                    .map(|window| window.fullscreen)
                    .unwrap_or(false);
                if fullscreen && self.visible {
                    self.hide_keyboard();
                } else {
                    self.fullscreen_deadline = Some(now_ms.saturating_add(1_000));
                }
            }
        }

        if let Some(deadline) = self.auto_show_deadline
            && now_ms >= deadline
        {
            let mode = config::show_mode(&self.config);
            if mode != ShowMode::Auto || !self.tablet.effective_tablet() {
                self.auto_show_deadline = None;
            } else {
                if self.refresh_text_focus() {
                    self.show_keyboard();
                } else {
                    self.hide_keyboard();
                }
                self.auto_show_deadline = Some(now_ms.saturating_add(1_000));
            }
        }
    }

    /// Test helper for pressing a labelled key in the active frame.
    pub fn press_label(&mut self, label: &str, width: f64) -> bool {
        let Some(frame) = self.frame(width) else {
            return false;
        };
        let Some(placement) = frame.find_label(label) else {
            return false;
        };
        let key = placement.key.clone();
        self.press_key(&key);
        true
    }
}

impl Drop for KeyboardApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn tablet_line_from_reading(reading: &tinshell_applets::domains::tablet::HelperReading) -> String {
    format!(
        "SW:{} TRUST:{} TILT:{} LU:{}",
        u8::from(reading.sw),
        u8::from(reading.trusted),
        u8::from(reading.tilted),
        u8::from(reading.landscape_upright)
    )
}

fn pointer_button(code: u32) -> PointerButton {
    match code {
        0x110 => PointerButton::Left,
        0x111 => PointerButton::Right,
        0x112 => PointerButton::Middle,
        other => PointerButton::Other(other),
    }
}

fn key_from_window_event(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
    if let Some(ch) = utf8.and_then(|text| text.chars().next())
        && !ch.is_control()
    {
        return Some(Key::Character(ch));
    }
    keysym.and_then(Key::from_keysym)
}

fn config_number_text(config: &ConfigStore, path: &str, fallback: &str) -> String {
    config
        .get(path)
        .map(Value::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn disabled_stub(_app: &mut KeyboardApp, _args: &[String]) -> tinshell_ipc::Reply {
    tinshell_ipc::Reply::text("keyboard: disabled (keyboard.enabled=false)")
}

impl WindowApplication for KeyboardApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        if !self.enabled || !self.visible {
            return Vec::new();
        }
        let width = self.surface_width();
        let Some(frame) = self.frame(width) else {
            return Vec::new();
        };
        let spec = crate::window::keyboard_window_spec(&self.env.identity, width, frame.height);
        let region = if self.surface_height > 0.0
            && self.configured_frame_height > 0.0
            && (self.configured_frame_height - frame.height).abs() > 0.5
        {
            crate::window::keyboard_input_region(
                width,
                self.surface_height,
                self.configured_frame_height,
                1.0,
            )
        } else {
            let surface_height = if self.surface_height > 0.0 {
                self.surface_height
            } else {
                frame.height
            };
            crate::window::keyboard_input_region(width, surface_height, frame.height, 1.0)
        };
        vec![WindowBinding::new("keyboard", spec).input_region(region)]
    }

    fn window_event(&mut self, _key: &str, event: &WindowEvent) {
        let _ = self.handle_window_event(event);
    }

    fn render_window(
        &mut self,
        _key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let width = if width > 0 {
            f64::from(width)
        } else {
            self.surface_width()
        };
        let Some(frame) = self.frame(width) else {
            return Err("keyboard frame unavailable".to_string());
        };
        let surface_height = if height > 0 {
            f64::from(height)
        } else if frame.height > 0.0 {
            frame.height
        } else {
            1.0
        };
        let view = self.render_view(width);
        let style = style::KeyboardStyle::from_config(&self.config);
        crate::render::render_surface(&view, &style, surface_height, scale)
            .map_err(|error| error.to_string())
    }
}

impl ConfigApp for KeyboardApp {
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
    use crate::layout::KeyAlign;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::{InputEvent, PointerButton};

    #[derive(Default)]
    struct ProbeState {
        monitors: Vec<MonitorInfo>,
        active: Option<ActiveWindowInfo>,
        monitor_calls: usize,
        active_calls: usize,
    }

    struct StubProbe(Rc<RefCell<ProbeState>>);

    impl WindowProbe for StubProbe {
        fn monitors(&mut self) -> Vec<MonitorInfo> {
            let mut state = self.0.borrow_mut();
            state.monitor_calls += 1;
            state.monitors.clone()
        }

        fn active_window(&mut self) -> Option<ActiveWindowInfo> {
            let mut state = self.0.borrow_mut();
            state.active_calls += 1;
            state.active.clone()
        }
    }

    struct RecordingBackend {
        log: Rc<RefCell<Vec<String>>>,
        daemon: Rc<RefCell<bool>>,
    }

    impl KeyBackend for RecordingBackend {
        fn ensure_daemon(&mut self) {
            *self.daemon.borrow_mut() = true;
        }

        fn send_key(&mut self, keysym: &str) {
            self.log.borrow_mut().push(format!("key:{keysym}"));
        }

        fn send_text(&mut self, text: &str) {
            self.log.borrow_mut().push(format!("text:{text}"));
        }

        fn send_key_checked(&mut self, keysym: &str) -> bool {
            self.log.borrow_mut().push(format!("checked:{keysym}"));
            true
        }
    }

    fn test_env(name: &str) -> (PathBuf, AppEnv) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-keyboard-app-{}--{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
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
            dir.clone(),
            AppEnv {
                identity: tinshell_app::AppIdentity::development("keyboard", "keyboard"),
                paths,
            },
        )
    }

    struct Harness {
        dir: PathBuf,
        app: KeyboardApp,
        log: Rc<RefCell<Vec<String>>>,
        daemon: Rc<RefCell<bool>>,
        probe: Rc<RefCell<ProbeState>>,
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn harness(name: &str, config_override: Option<&str>, monitors: Vec<MonitorInfo>) -> Harness {
        let (dir, env) = test_env(name);
        if let Some(contents) = config_override {
            fs::create_dir_all(&env.paths.config_dir).unwrap();
            fs::write(env.paths.config_file("keyboard"), contents).unwrap();
        }
        let log = Rc::new(RefCell::new(Vec::new()));
        let daemon = Rc::new(RefCell::new(false));
        let probe = Rc::new(RefCell::new(ProbeState {
            monitors,
            active: None,
            monitor_calls: 0,
            active_calls: 0,
        }));
        let backend = RecordingBackend {
            log: Rc::clone(&log),
            daemon: Rc::clone(&daemon),
        };
        let app = KeyboardApp::mount_with(
            env,
            &[],
            Box::new(backend),
            Box::new(StubProbe(Rc::clone(&probe))),
        )
        .unwrap();
        Harness {
            dir,
            app,
            log,
            daemon,
            probe,
        }
    }

    #[test]
    fn modifier_keysyms_do_not_map_to_keyboard_input() {
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            assert_eq!(key_from_window_event(Some(keysym), None), None);
        }
        assert_eq!(key_from_window_event(Some(0xff51), None), Some(Key::Left));
        assert_eq!(
            key_from_window_event(Some(u32::from('a')), Some("a")),
            Some(Key::Character('a'))
        );
    }

    fn key_def(
        keysym: Option<&str>,
        action: Option<KeyAction>,
        text: Option<&str>,
        repeat: bool,
    ) -> KeyDef {
        KeyDef {
            label: None,
            keysym: keysym.map(str::to_string),
            shift_keysym: None,
            text: text.map(str::to_string),
            swipe_keysym: None,
            action,
            width: None,
            repeat,
            align: KeyAlign::Center,
        }
    }

    fn drain_log(log: &Rc<RefCell<Vec<String>>>) -> Vec<String> {
        log.borrow_mut().drain(..).collect()
    }

    #[test]
    fn enabled_mount_migrates_layout_and_start_runs_daemon_and_probe() {
        let mut h = harness(
            "migrate",
            Some(r#"{"enabled":true,"layout":"thumbs","showMode":"auto"}"#),
            vec![MonitorInfo {
                width: 2880.0,
                height: 1800.0,
                transform: 0,
                scale: 2.0,
            }],
        );
        assert!(h.app.enabled);
        assert_eq!(h.app.layout, Layout::Thumbs);
        assert_eq!(h.app.state.layout(), Layout::Thumbs);
        assert!(h.app.config.get("layout").is_none());
        assert!(!*h.daemon.borrow());
        h.app.start();
        assert!(*h.daemon.borrow());
        assert_eq!(h.probe.borrow().monitor_calls, 1);
        assert_eq!(h.app.monitor_width, 1440.0);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(h.app.env.paths.config_file("keyboard")).unwrap(),
        )
        .unwrap();
        assert!(saved.get("layout").is_none());
        assert_eq!(saved["showMode"], Value::from("auto"));
        h.app.config.reload().unwrap();
        assert_eq!(h.app.config.get("showMode"), Some(&Value::from("auto")));
    }

    #[test]
    fn disabled_mount_leaves_config_and_state_untouched() {
        let mut h = harness(
            "disabledmount",
            Some(r#"{"enabled":false,"layout":"thumbs"}"#),
            vec![],
        );
        assert!(!h.app.enabled);
        assert_eq!(h.app.layout, Layout::Standard);
        assert!(h.app.config.get("layout").is_some());
        assert!(
            !h.app
                .env
                .paths
                .state_file("keyboard", "state.json")
                .exists()
        );
        h.app.start();
        assert!(!*h.daemon.borrow());
        assert_eq!(h.probe.borrow().monitor_calls, 0);
    }

    #[test]
    fn ensure_started_runs_the_startup_probe_and_daemon_once() {
        let mut h = harness(
            "ensure-started",
            Some(r#"{"enabled":true}"#),
            vec![MonitorInfo {
                width: 2880.0,
                height: 1800.0,
                transform: 0,
                scale: 2.0,
            }],
        );
        h.app.ensure_started();
        assert!(*h.daemon.borrow());
        assert_eq!(h.probe.borrow().monitor_calls, 1);
        assert_eq!(h.app.monitor_width, 1440.0);
        h.app.ensure_started();
        assert_eq!(h.probe.borrow().monitor_calls, 1);
    }

    #[test]
    fn show_hide_toggle_and_timer_lifecycle() {
        let mut h = harness(
            "visibility",
            Some(r#"{"enabled":true}"#),
            vec![MonitorInfo {
                width: 2880.0,
                height: 1800.0,
                transform: 0,
                scale: 2.0,
            }],
        );
        h.app.start();
        assert!(!h.app.visible);
        h.app.show_keyboard();
        assert!(h.app.visible);
        assert_eq!(h.app.next_deadline(), Some(1_000));
        h.app.hide_keyboard();
        assert!(!h.app.visible);
        assert_eq!(h.app.next_deadline(), None);
        h.app.toggle();
        assert!(h.app.visible);
        h.app.toggle();
        assert!(!h.app.visible);
        h.app.toggle();
        h.app.tick(1_000);
        assert!(h.app.visible);
        assert_eq!(h.app.next_deadline(), Some(2_000));
    }

    #[test]
    fn fullscreen_poll_hides_and_monitor_poll_refits_layout() {
        let mut h = harness(
            "polls",
            Some(r#"{"enabled":true}"#),
            vec![MonitorInfo {
                width: 2880.0,
                height: 1800.0,
                transform: 0,
                scale: 2.0,
            }],
        );
        h.app.start();
        h.app.show_keyboard();
        h.probe.borrow_mut().monitors = vec![MonitorInfo {
            width: 5760.0,
            height: 1800.0,
            transform: 0,
            scale: 2.0,
        }];
        h.app.tick(1_000);
        assert!(h.app.visible);
        h.app.tick(2_000);
        assert_eq!(h.app.monitor_width, 2880.0);
        let frame = h.app.frame(2880.0).unwrap();
        assert_eq!(frame.unit_px, 67.0);
        h.probe.borrow_mut().active = Some(ActiveWindowInfo {
            fullscreen: true,
            class: "kitty".to_string(),
        });
        h.app.tick(3_000);
        assert!(!h.app.visible);
        assert_eq!(h.app.next_deadline(), None);
    }

    #[test]
    fn tablet_edges_follow_show_mode_and_hide_unconditionally_on_off() {
        let mut h = harness(
            "tabletedge",
            Some(r#"{"enabled":true,"showMode":"hide"}"#),
            vec![MonitorInfo {
                width: 1440.0,
                height: 900.0,
                transform: 0,
                scale: 1.0,
            }],
        );
        h.app.start();
        h.app.apply_tablet_state(true, true, true, false);
        h.app.tick(500);
        assert!(!h.app.visible);
        h.app.set_show_mode("show").unwrap();
        assert!(h.app.visible);
        h.app.apply_tablet_state(false, true, false, true);
        assert!(!h.app.visible);
        h.app.set_show_mode("show").unwrap();
        assert!(h.app.visible);
        h.app.apply_tablet_state(true, true, true, false);
        h.app.tick(1_000);
        assert!(h.app.visible);
        h.app.apply_tablet_state(false, true, false, true);
        assert!(!h.app.visible);
        h.app.apply_tablet_state(false, false, true, false);
        assert!(!h.app.visible);
    }

    #[test]
    fn auto_mode_follows_text_focus_fullscreen_and_override_edges() {
        let mut h = harness(
            "automode",
            Some(r#"{"enabled":true,"showMode":"auto"}"#),
            vec![MonitorInfo {
                width: 1440.0,
                height: 900.0,
                transform: 0,
                scale: 1.0,
            }],
        );
        h.app.start();
        h.probe.borrow_mut().active = Some(ActiveWindowInfo {
            fullscreen: false,
            class: "  KitTy  ".to_string(),
        });
        h.app.apply_tablet_state(true, true, true, false);
        h.app.tick(500);
        assert!(h.app.visible);
        assert!(h.app.next_deadline().is_some());
        h.probe.borrow_mut().active = Some(ActiveWindowInfo {
            fullscreen: false,
            class: "mpv".to_string(),
        });
        h.app.tick(1_500);
        assert!(!h.app.visible);
        h.probe.borrow_mut().active = Some(ActiveWindowInfo {
            fullscreen: true,
            class: "firefox".to_string(),
        });
        h.app.tick(2_500);
        assert!(!h.app.visible);
        h.app.set_show_mode("hide").unwrap();
        assert_eq!(h.app.next_deadline(), None);

        h.app.set_show_mode("auto").unwrap();
        h.app.apply_tablet_state(false, true, false, true);
        h.app.set_tablet_override("on").unwrap();
        assert_eq!(
            h.app.tablet_info(),
            "override=on switch=false tilted=false tablet=yes"
        );
        h.app.tick(h.app.now_ms + 500);
        h.probe.borrow_mut().active = Some(ActiveWindowInfo {
            fullscreen: false,
            class: "kitty".to_string(),
        });
        h.app.tick(h.app.now_ms + 1_000);
        assert!(h.app.visible);
        h.app.set_tablet_override("off").unwrap();
        assert!(!h.app.visible);
        h.app.set_tablet_override("auto").unwrap();
        assert_eq!(
            h.app.tablet_info(),
            "override=auto switch=false tilted=false tablet=no"
        );
    }

    #[test]
    fn modifiers_text_and_actions_emit_expected_keys() {
        let mut h = harness("keys", Some(r#"{"enabled":true}"#), vec![]);
        assert!(h.app.press_label("a", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:a"]);
        assert!(h.app.press_label("⇧", 1440.0));
        assert!(h.app.shift);
        assert!(!h.app.caps);
        assert!(h.app.press_label("1", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:exclam", "key:space"]);
        assert!(!h.app.shift);
        assert!(h.app.press_label("⇪", 1440.0));
        assert!(h.app.caps);
        assert!(!h.app.shift);
        assert!(h.app.press_label("a", 1440.0));
        assert!(h.app.press_label("1", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:A", "key:exclam", "key:space"]);
        assert!(h.app.caps);
        assert!(h.app.press_label("⇧", 1440.0));
        assert!(h.app.shift);
        assert!(!h.app.caps);
        assert!(h.app.press_label("a", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:A"]);
        assert!(!h.app.shift);
        assert!(h.app.press_label(".", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:period", "key:space"]);
        assert!(h.app.press_label(",", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:comma", "key:space"]);
        assert!(h.app.press_label("123", 1440.0));
        assert!(h.app.symbols);
        assert!(h.app.press_label("!", 1440.0));
        assert_eq!(drain_log(&h.log), vec!["key:exclam", "key:space"]);
        assert!(h.app.press_label("abc", 1440.0));
        assert!(!h.app.symbols);
        assert!(!h.app.emoji);

        h.app
            .press_key(&key_def(None, Some(KeyAction::Emoji), None, false));
        assert!(h.app.emoji);
        assert!(!h.app.symbols);
        h.app
            .press_key(&key_def(None, Some(KeyAction::Symbols), None, false));
        assert!(h.app.symbols);
        assert!(!h.app.emoji);
        h.app
            .press_key(&key_def(None, Some(KeyAction::Letters), None, false));
        assert!(!h.app.symbols);
        assert!(!h.app.emoji);
        h.app.press_key(&key_def(None, None, Some("😀"), false));
        assert_eq!(drain_log(&h.log), vec!["text:😀"]);
        h.app.swipe_key("exclam");
        h.app.gap_tap();
        assert_eq!(drain_log(&h.log), vec!["key:exclam", "key:space"]);
        h.app
            .press_key(&key_def(None, Some(KeyAction::Enter), None, false));
        h.app
            .press_key(&key_def(None, Some(KeyAction::Tab), None, false));
        assert_eq!(drain_log(&h.log), vec!["key:Return", "key:Tab"]);
        assert_eq!(h.app.layout, Layout::Standard);
        h.app
            .press_key(&key_def(None, Some(KeyAction::Layout), None, false));
        assert_eq!(h.app.layout, Layout::Thumbs);
        h.app.show_keyboard();
        assert!(h.app.visible);
        h.app
            .press_key(&key_def(None, Some(KeyAction::Hide), None, false));
        assert!(!h.app.visible);
    }

    #[test]
    fn repeat_runs_after_delay_stops_on_release_and_hide() {
        let mut h = harness(
            "repeat",
            Some(r#"{"enabled":true,"repeat":{"delayMs":100,"rateHz":10}}"#),
            vec![],
        );
        let space = key_def(None, Some(KeyAction::Space), None, true);
        h.app.press_key(&space);
        assert_eq!(drain_log(&h.log), vec!["key:space"]);
        assert_eq!(h.app.repeat.phase(), RepeatPhase::Delay);
        assert_eq!(
            h.app.repeat_info(),
            "phase=delay keysym=space delayMs=100 rateHz=10"
        );
        h.app.tick(99);
        assert!(drain_log(&h.log).is_empty());
        h.app.tick(100);
        assert_eq!(drain_log(&h.log), vec!["key:space"]);
        assert_eq!(h.app.repeat.phase(), RepeatPhase::Repeat);
        h.app.tick(200);
        assert_eq!(drain_log(&h.log), vec!["key:space"]);
        h.app.release_key();
        assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
        h.app.tick(300);
        assert!(drain_log(&h.log).is_empty());

        h.app
            .press_key(&key_def(None, Some(KeyAction::Backspace), None, true));
        assert_eq!(drain_log(&h.log), vec!["key:BackSpace"]);
        h.app.hide_keyboard();
        assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
        h.app.tick(400);
        assert!(drain_log(&h.log).is_empty());
    }

    #[test]
    fn pointer_and_touch_input_drive_key_actions_and_stop_repeat() {
        let mut h = harness("inputs", Some(r#"{"enabled":true}"#), vec![]);
        let frame = h.app.frame(1440.0).unwrap();
        let key = frame.find_label("a").unwrap();
        let point = Point::new(key.rect.x + 4.0, key.rect.y + 4.0);
        h.app.handle_input_event(
            &InputEvent::PointerDown {
                point,
                button: PointerButton::Left,
                source: tinshell_ui::InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(drain_log(&h.log), vec!["key:a"]);
        h.app.handle_input_event(
            &InputEvent::PointerUp {
                point,
                button: PointerButton::Left,
                source: tinshell_ui::InputSource::Pointer,
            },
            &frame,
        );
        let space = frame
            .keys
            .iter()
            .find(|placement| placement.key.action == Some(KeyAction::Space))
            .unwrap();
        let space_point = Point::new(space.rect.x + 4.0, space.rect.y + 4.0);
        h.app.touch_down(1, space_point, &frame);
        assert_eq!(drain_log(&h.log), vec!["key:space"]);
        assert_eq!(h.app.repeat.phase(), RepeatPhase::Delay);
        h.app.touch_up(1, space_point, &frame);
        assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
        assert!(h.app.render_view(1440.0).pressed.is_empty());
        assert!(h.log.borrow().is_empty());
    }

    #[test]
    fn window_events_drive_touches_pointers_and_cancel_releases() {
        let mut h = harness("window-events", Some(r#"{"enabled":true}"#), vec![]);
        let window = tinshell_app::WindowId(1);
        assert!(h.app.handle_window_event(&WindowEvent::Configure {
            window,
            width: 1440,
            height: 320,
        }));
        let frame = h.app.frame(1440.0).unwrap();
        let offset = (320.0 - frame.height).max(0.0);
        let key = frame.find_label("a").unwrap();
        let point = Point::new(key.rect.x + 4.0, key.rect.y + 4.0 + offset);
        assert!(h.app.handle_window_event(&WindowEvent::Touch {
            window,
            phase: TouchPhase::Down,
            id: 3,
            x: point.x,
            y: point.y,
        }));
        assert_eq!(drain_log(&h.log), vec!["key:a"]);
        assert!(h.app.handle_window_event(&WindowEvent::Touch {
            window,
            phase: TouchPhase::Up,
            id: 3,
            x: point.x,
            y: point.y,
        }));
        let motion = WindowEvent::Pointer {
            window,
            kind: PointerKind::Motion,
            source: tinshell_app::InputSource::Pointer,
            x: point.x,
            y: point.y,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(h.app.handle_window_event(&motion));
        assert!(h.app.render_view(1440.0).hovered.is_some());
        assert!(h.app.handle_window_event(&WindowEvent::Pointer {
            window,
            kind: PointerKind::Press(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: point.x,
            y: point.y,
            modifiers: Default::default(),
            serial: None,
        }));
        assert_eq!(drain_log(&h.log), vec!["key:a"]);
        assert!(h.app.handle_window_event(&WindowEvent::Pointer {
            window,
            kind: PointerKind::Release(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: point.x,
            y: point.y,
            modifiers: Default::default(),
            serial: None,
        }));
        let space = frame
            .keys
            .iter()
            .find(|placement| placement.key.action == Some(KeyAction::Space))
            .unwrap();
        let space_point = Point::new(space.rect.x + 4.0, space.rect.y + 4.0 + offset);
        assert!(h.app.handle_window_event(&WindowEvent::Touch {
            window,
            phase: TouchPhase::Down,
            id: 4,
            x: space_point.x,
            y: space_point.y,
        }));
        assert_eq!(h.app.repeat.phase(), RepeatPhase::Delay);
        assert!(h.app.handle_window_event(&WindowEvent::Touch {
            window,
            phase: TouchPhase::Cancel,
            id: 4,
            x: space_point.x,
            y: space_point.y,
        }));
        assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
        let key_event = WindowEvent::Key {
            window,
            keycode: 0,
            keysym: Some(u32::from('b')),
            utf8: Some("b".into()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        };
        assert!(h.app.handle_window_event(&key_event));
        assert!(!drain_log(&h.log).iter().any(|line| line == "key:b"));
    }

    #[test]
    fn resize_keeps_input_region_on_configured_surface_until_configure() {
        let mut h = harness(
            "resize-region",
            Some(r#"{"enabled":true}"#),
            vec![MonitorInfo {
                width: 1440.0,
                height: 900.0,
                transform: 0,
                scale: 1.0,
            }],
        );
        h.app.start();
        h.app.show_keyboard();
        let window = tinshell_app::WindowId(1);
        let standard = h.app.frame(1440.0).unwrap();
        assert!(h.app.handle_window_event(&WindowEvent::Configure {
            window,
            width: 1440,
            height: standard.height as u32,
        }));
        let initial = h.app.window_bindings();
        assert_eq!(
            initial[0].input_region.as_ref().unwrap().rects()[0].height,
            standard.height as i32
        );
        h.app.monitor_width = 6000.0;
        let resized = h.app.frame(1440.0).unwrap();
        assert_ne!(resized.height, standard.height);
        let pending = h.app.window_bindings();
        match &pending[0].spec.kind {
            tinshell_window::WindowKind::Layer(layer) => {
                assert_eq!(
                    layer.height,
                    tinshell_window::SurfaceDimension::Px(resized.height as u32)
                );
            }
            _ => panic!("expected keyboard layer window"),
        }
        assert_eq!(
            pending[0].input_region, initial[0].input_region,
            "input region must stay on the configured surface until configure"
        );
        assert!(h.app.handle_window_event(&WindowEvent::Configure {
            window,
            width: 1440,
            height: resized.height as u32,
        }));
        let settled = h.app.window_bindings();
        let rect = settled[0].input_region.as_ref().unwrap().rects()[0];
        assert_eq!(rect.y, 0);
        assert_eq!(rect.height, resized.height as i32);
        assert_eq!(rect.width, 1440);
    }

    #[test]
    fn taller_configured_surface_anchors_input_region_to_the_panel() {
        let mut h = harness(
            "taller-surface",
            Some(r#"{"enabled":true}"#),
            vec![MonitorInfo {
                width: 1440.0,
                height: 900.0,
                transform: 0,
                scale: 1.0,
            }],
        );
        h.app.start();
        h.app.show_keyboard();
        let frame = h.app.frame(1440.0).unwrap();
        let surface_height = frame.height + 64.0;
        assert!(h.app.handle_window_event(&WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 1440,
            height: surface_height as u32,
        }));
        let bindings = h.app.window_bindings();
        let rect = bindings[0].input_region.as_ref().unwrap().rects()[0];
        assert_eq!(rect.y, 64);
        assert_eq!(rect.height, frame.height as i32);
        let rendered = h
            .app
            .render_window("keyboard", 1440, surface_height as u32, 1.0)
            .unwrap();
        assert_eq!(rendered.height(), surface_height as i32);
    }

    #[test]
    fn service_hooks_tick_repeat_and_drain_tablet_stream() {
        let (dir, env) = test_env("hooks-tick");
        fs::create_dir_all(&env.paths.config_dir).unwrap();
        fs::write(
            env.paths.config_file("keyboard"),
            r#"{"enabled":true,"repeat":{"delayMs":50,"rateHz":20}}"#,
        )
        .unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let daemon = Rc::new(RefCell::new(false));
        let probe = Rc::new(RefCell::new(ProbeState::default()));
        let backend = RecordingBackend {
            log: Rc::clone(&log),
            daemon: Rc::clone(&daemon),
        };
        let mut app = KeyboardApp::mount_with(
            env,
            &[],
            Box::new(backend),
            Box::new(StubProbe(Rc::clone(&probe))),
        )
        .unwrap();
        app.tablet_stream_started = true;
        let sender = app.tablet_lines_tx.clone();
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        KeyboardApp::attach_service_hooks(&mut service);
        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wake_flag = Arc::clone(&woke);
        service.state.attach_wake_notifier(Arc::new(move || {
            wake_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }));

        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        assert!(
            service.next_deadline_ms().is_none(),
            "idle enabled keyboard kept a poll deadline"
        );
        sender.send("SW:1 TRUST:1 TILT:1 LU:0".to_string()).unwrap();
        let _ = service
            .poll(Some(std::time::Duration::from_millis(10)))
            .unwrap();
        assert!(service.state.tablet.state().switch);
        assert!(
            service.next_deadline_ms().unwrap() >= 400,
            "tablet edge armed a 100 ms poll deadline"
        );
        service.state.tablet_wake.signal();
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst));

        drain_log(&log);
        let space = key_def(None, Some(KeyAction::Space), None, true);
        service.state.press_key(&space);
        let started = std::time::Instant::now();
        while log.borrow().len() < 2 && started.elapsed() < std::time::Duration::from_secs(2) {
            let _ = service
                .poll(Some(std::time::Duration::from_millis(20)))
                .unwrap();
        }
        assert!(log.borrow().len() >= 2);
        service.state.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn shared_tablet_stream_edges_and_overrides_update_visibility() {
        let mut h = harness(
            "stream-edges",
            Some(r#"{"enabled":true,"showMode":"auto"}"#),
            vec![MonitorInfo {
                width: 1440.0,
                height: 900.0,
                transform: 0,
                scale: 1.0,
            }],
        );
        h.app.start();
        h.probe.borrow_mut().active = Some(ActiveWindowInfo {
            fullscreen: false,
            class: "kitty".to_string(),
        });
        let reading = tinshell_applets::domains::tablet::HelperReading {
            sw: true,
            trusted: true,
            tilted: true,
            landscape_upright: false,
        };
        assert_eq!(
            tablet_line_from_reading(&reading),
            "SW:1 TRUST:1 TILT:1 LU:0"
        );
        let sender = h.app.tablet_lines_tx.clone();
        sender.send(tablet_line_from_reading(&reading)).unwrap();
        h.app.poll_tablet_stream();
        assert!(h.app.tablet.state().switch);
        assert!(!h.app.visible);
        h.app.tick(499);
        assert!(!h.app.visible);
        h.app.tick(500);
        assert!(h.app.visible);

        sender.send("SW:0 TRUST:1 TILT:0 LU:1".to_string()).unwrap();
        h.app.tick(600);
        assert!(!h.app.tablet.effective_tablet());
        assert!(!h.app.visible);

        h.app.set_tablet_override("on").unwrap();
        h.app.tick(1_100);
        assert!(h.app.visible);
        h.app.set_tablet_override("off").unwrap();
        assert!(!h.app.visible);
        h.app.set_tablet_override("auto").unwrap();
        assert_eq!(
            h.app.tablet_info(),
            "override=auto switch=false tilted=false tablet=no"
        );
    }

    #[test]
    fn tablet_watchdog_registers_once_and_releases_the_shared_subscription() {
        let (dir, env) = test_env("watchdog-refcount");
        fs::create_dir_all(&env.paths.config_dir).unwrap();
        fs::write(env.paths.config_file("keyboard"), r#"{"enabled":true}"#).unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let daemon = Rc::new(RefCell::new(false));
        let probe = Rc::new(RefCell::new(ProbeState::default()));
        let backend = RecordingBackend {
            log: Rc::clone(&log),
            daemon: Rc::clone(&daemon),
        };
        let mut app = KeyboardApp::mount_with(
            env,
            &[],
            Box::new(backend),
            Box::new(StubProbe(Rc::clone(&probe))),
        )
        .unwrap();
        assert!(app.start_tablet_watchdog());
        assert!(app.tablet_stream_started);
        assert!(app.tablet_subscription.is_some());
        assert!(app.start_tablet_watchdog());
        assert!(app.tablet_subscription.is_some());
        app.shutdown();
        assert!(!app.tablet_stream_started);
        assert!(app.tablet_subscription.is_none());
        assert!(app.start_tablet_watchdog());
        assert!(app.tablet_subscription.is_some());
        app.shutdown();
        let _ = fs::remove_dir_all(dir);
    }
}
