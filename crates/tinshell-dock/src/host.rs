//! Runtime event routing for the dock: input, focus, outputs and timers.

use std::time::{SystemTime, UNIX_EPOCH};

use cairo::ImageSurface;
use tinshell_app::{
    InputSource as RuntimeInputSource, OutputEvent, OutputId, OutputInfo, OutputTransform,
    PointerKind, RuntimeEvent, ServiceHooks, TouchPhase, WindowApplication, WindowBinding,
    WindowEvent, WindowId, event_window,
};
use tinshell_ui::InputSource;
use tinshell_ui::{HeadlessSurface, RenderTarget};
use tinshell_window::WindowSpec;

use crate::app::DockApp;
use crate::clock::DialTime;
use crate::input::{PanelOrigin, RouteEvent};
use crate::row::RowAction;

const PRIMARY_POINTER_BUTTON: u32 = 0x110;

/// Role of a hosted layer window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockWindowRole {
    Pill,
    Menu,
    Corner,
}

/// Logical output size in surface coordinates.
pub fn logical_output_size(info: &OutputInfo) -> Option<(f64, f64)> {
    let (mode_width, mode_height) = if info.mode_width > 0 && info.mode_height > 0 {
        (info.mode_width, info.mode_height)
    } else if info.physical_width > 0 && info.physical_height > 0 {
        (info.physical_width as u32, info.physical_height as u32)
    } else {
        return None;
    };
    let rotated = matches!(
        info.transform,
        OutputTransform::Rotate90
            | OutputTransform::Rotate270
            | OutputTransform::Flipped90
            | OutputTransform::Flipped270
    );
    let (width, height) = if rotated {
        (mode_height, mode_width)
    } else {
        (mode_width, mode_height)
    };
    let scale = if info.scale > 0 {
        info.scale as f64
    } else {
        1.0
    };
    Some((width as f64 / scale, height as f64 / scale))
}

/// Wall-clock reading from the system clock. The shared runtime has no local
/// timezone helper, so the reading is UTC until one is provided.
pub fn wall_dial_time() -> DialTime {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let day = seconds % 86_400;
    let hour = (day / 3_600) as u32;
    let minute = ((day % 3_600) / 60) as u32;
    let second = (day % 60) as u32;
    DialTime::fixed(hour, minute, second)
}

impl WindowApplication for DockApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let specs = self.layer_specs();
        let mut bindings = Vec::with_capacity(specs.len());
        for (index, spec) in specs.into_iter().enumerate() {
            let key = match index {
                0 => "pill",
                1 => "menu",
                _ => "corner",
            };
            let binding = WindowBinding::new(key, WindowSpec::layer(spec));
            if index == 0 {
                bindings.push(binding.input_region(crate::surface::surface_input_region(
                    &self.router,
                    &self.row,
                    &self.typed_config,
                )));
            } else {
                bindings.push(binding);
            }
        }
        bindings
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let role = match key {
            "pill" => DockWindowRole::Pill,
            "menu" => DockWindowRole::Menu,
            "corner" => DockWindowRole::Corner,
            _ => return,
        };
        self.register_window(event_window(event), role);
        let now_ms = self.host_now_ms;
        let _ = self.handle_window_event(event, now_ms);
    }

    fn render_window(
        &mut self,
        _key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if _key == "pill" {
            let mut scene = crate::render::DockScene::from_row(
                &self.typed_config,
                &self.row,
                &self.clock,
                &self.samples,
            );
            scene.opacity = self.opacity(self.host_now_ms as f64);
            return crate::render::render_scene_surface(&scene, scale)
                .map_err(|error| error.to_string());
        }
        HeadlessSurface::render(
            RenderTarget::new(f64::from(width.max(1)), f64::from(height.max(1)), scale),
            |_| {},
        )
        .map_err(|error| error.to_string())
    }
}

impl DockApp {
    /// Attach hooks that drive clock, fade and input deadlines from the loop.
    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_deadline(|app: &Self| app.next_deadline_ms())
            .with_tick(|app, now_ms| app.tick(now_ms))
    }

    pub fn register_window(&mut self, window: WindowId, role: DockWindowRole) {
        self.windows.insert(window, role);
    }

    pub fn window_role(&self, window: WindowId) -> Option<DockWindowRole> {
        self.windows.get(&window).copied()
    }

    /// Apply an initial output snapshot from the runtime.
    pub fn apply_outputs(&mut self, outputs: &[OutputInfo]) {
        for info in outputs {
            self.outputs.insert(info.id, info.clone());
        }
        if self.selected_output.is_none() {
            self.selected_output = self.outputs.keys().next().copied();
        }
        self.refresh_output();
    }

    pub fn handle_output_event(&mut self, event: OutputEvent) {
        self.outputs.insert(event.output.id, event.output);
        if self.selected_output.is_none() {
            self.selected_output = self.outputs.keys().next().copied();
        }
        self.refresh_output();
    }

    fn refresh_output(&mut self) {
        let Some(info) = self
            .selected_output
            .and_then(|id| self.outputs.get(&id).cloned())
        else {
            return;
        };
        self.output_origin = (info.x, info.y);
        let Some((width, height)) = logical_output_size(&info) else {
            return;
        };
        if width > 0.0 && height > 0.0 && self.screen_size != (width, height) {
            let now = self.host_now_ms as f64;
            self.set_screen_size(width, height);
            self.router.attach(&self.row, &self.typed_config, now);
        }
    }

    pub fn consume_runtime_events(
        &mut self,
        events: Vec<RuntimeEvent>,
        now_ms: u64,
    ) -> Vec<RouteEvent> {
        let mut routed = Vec::new();
        for event in events {
            routed.extend(self.handle_runtime_event(event, now_ms));
        }
        routed
    }

    pub fn handle_runtime_event(&mut self, event: RuntimeEvent, now_ms: u64) -> Vec<RouteEvent> {
        match event {
            RuntimeEvent::Window(event) => self.handle_window_event(&event, now_ms),
            RuntimeEvent::Output(event) => {
                self.handle_output_event(event);
                Vec::new()
            }
            RuntimeEvent::Timer(_) | RuntimeEvent::Service(_) | RuntimeEvent::Ipc(_) => Vec::new(),
        }
    }

    pub fn handle_window_event(&mut self, event: &WindowEvent, now_ms: u64) -> Vec<RouteEvent> {
        let now = now_ms as f64;
        self.host_now_ms = now_ms;
        match event {
            WindowEvent::Configure { window, .. } => {
                self.configured_windows.insert(*window);
                Vec::new()
            }
            WindowEvent::Close(window) => {
                let role = self.windows.remove(window);
                self.configured_windows.remove(window);
                if self.focused_window == Some(*window) {
                    self.focused_window = None;
                }
                if role.is_none() {
                    return Vec::new();
                }
                let menu_open = self.menus.open.is_some();
                if menu_open {
                    self.menus.close();
                }
                if self.panel_hub.is_open() {
                    self.close_open_panel(now);
                }
                if self.row.is_overflow_panel_open() {
                    self.close_overflow_panel(now);
                }
                Vec::new()
            }
            WindowEvent::Focus { window, focused } => {
                if *focused {
                    self.focused_window = Some(*window);
                } else if self.focused_window == Some(*window) {
                    self.focused_window = None;
                }
                let role = self.window_role(*window);
                let events = self
                    .router
                    .route_focus(*focused && role == Some(DockWindowRole::Pill), now);
                self.apply_route_events(events, now)
            }
            WindowEvent::Pointer {
                window,
                kind,
                source,
                x,
                y,
            } => {
                let role = self.window_role(*window);
                let source = match source {
                    RuntimeInputSource::Pointer => InputSource::Pointer,
                    RuntimeInputSource::Touch => InputSource::Touch,
                };
                if role == Some(DockWindowRole::Corner) {
                    if matches!(kind, PointerKind::Press(PRIMARY_POINTER_BUTTON)) {
                        self.corner_cancel(now);
                    }
                    return Vec::new();
                }
                if role != Some(DockWindowRole::Pill) {
                    return Vec::new();
                }
                let events = match kind {
                    PointerKind::Enter => {
                        self.router
                            .route_enter(&self.row, &self.typed_config, *x, *y, source, now)
                    }
                    PointerKind::Motion => {
                        self.router
                            .route_motion(&self.row, &self.typed_config, *x, *y, source, now)
                    }
                    PointerKind::Leave => self.router.route_leave(source, now),
                    PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => self
                        .router
                        .route_press(&self.row, &self.typed_config, *x, *y, source, now),
                    PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => self
                        .router
                        .route_release(&self.row, &self.typed_config, *x, *y, source, now),
                    PointerKind::Press(_) | PointerKind::Release(_) | PointerKind::Axis { .. } => {
                        Vec::new()
                    }
                };
                self.apply_route_events(events, now)
            }
            WindowEvent::Touch {
                window,
                phase,
                x,
                y,
                ..
            } => {
                let role = self.window_role(*window);
                if role == Some(DockWindowRole::Corner) {
                    if *phase == TouchPhase::Down {
                        self.corner_cancel(now);
                    }
                    return Vec::new();
                }
                if role != Some(DockWindowRole::Pill) {
                    return Vec::new();
                }
                let events = match phase {
                    TouchPhase::Down => self.router.route_press(
                        &self.row,
                        &self.typed_config,
                        *x,
                        *y,
                        InputSource::Touch,
                        now,
                    ),
                    TouchPhase::Motion => self.router.route_motion(
                        &self.row,
                        &self.typed_config,
                        *x,
                        *y,
                        InputSource::Touch,
                        now,
                    ),
                    TouchPhase::Up => self.router.route_release(
                        &self.row,
                        &self.typed_config,
                        *x,
                        *y,
                        InputSource::Touch,
                        now,
                    ),
                    TouchPhase::Cancel => self.router.route_leave(InputSource::Touch, now),
                };
                self.apply_route_events(events, now)
            }
            WindowEvent::Key {
                window,
                keysym,
                pressed,
                ..
            } => {
                if *pressed
                    && self.window_role(*window).is_some()
                    && matches!(*keysym, Some(0xff1b))
                {
                    self.close_keyboard_dismiss(now);
                }
                Vec::new()
            }
        }
    }

    fn corner_cancel(&mut self, now: f64) {
        if self.panel_hub.is_open() {
            self.close_open_panel(now);
        }
        if self.row.is_overflow_panel_open() {
            self.close_overflow_panel(now);
        }
        self.menus.close();
    }

    fn close_keyboard_dismiss(&mut self, now: f64) {
        if self.menus.open.is_some() {
            self.menus.close();
            return;
        }
        self.corner_cancel(now);
    }

    /// Apply routed row events to panel, reveal and clock state, returning the
    /// events for applet consumers.
    pub fn apply_route_events(&mut self, events: Vec<RouteEvent>, now_ms: f64) -> Vec<RouteEvent> {
        for event in &events {
            match event {
                RouteEvent::HoverEnter(name) => {
                    self.row.cursor_enter(name, now_ms);
                    if name == "overflow" {
                        self.clock.cursor_in_overflow = true;
                    }
                }
                RouteEvent::HoverLeave(name) => {
                    self.row.cursor_leave(name, now_ms);
                    if name == "overflow" {
                        self.clock.cursor_in_overflow = false;
                    }
                }
                RouteEvent::Leave(name) => {
                    self.row.cursor_leave(name, now_ms);
                    if name == "overflow" {
                        self.clock.cursor_in_overflow = false;
                    }
                }
                RouteEvent::Enter(name) | RouteEvent::EnterOpen(name) => {
                    self.row.note_interaction(name, now_ms);
                    self.open_panel_from_route(name, PanelOrigin::Pointer, now_ms, false);
                }
                RouteEvent::Motion(name) => self.row.note_interaction(name, now_ms),
                RouteEvent::PressOpen {
                    name,
                    origin,
                    from_touch,
                    ..
                } => {
                    if *from_touch {
                        self.row.cursor_leave(name, now_ms);
                    }
                    self.open_panel_from_route(name, *origin, now_ms, true);
                }
            }
        }
        events
    }

    fn open_panel_from_route(
        &mut self,
        name: &str,
        origin: PanelOrigin,
        now_ms: f64,
        toggle: bool,
    ) {
        if self.row.is_move_mode() {
            return;
        }
        if name == "overflow" {
            if self.row.is_overflow_panel_open() {
                if toggle {
                    self.close_overflow_panel(now_ms);
                }
                return;
            }
            self.row.set_overflow_panel_open(true, now_ms);
            self.clock.panel_toggled = true;
            if self.row.begin_reveal(now_ms) {
                self.row.complete_session(now_ms);
            }
            self.router
                .recompute_band(&self.row, &self.typed_config, now_ms);
            return;
        }
        if self.panel_hub.current() == Some(name) {
            self.row.note_interaction(name, now_ms);
            return;
        }
        if self.panel_hub.is_open() {
            self.close_open_panel(now_ms);
        }
        let _ = self.panel_hub.open_panel(name, origin);
        self.row.set_panel_open(name, true);
        self.panel_auto_close.set_panel_state(true, origin, now_ms);
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
    }

    /// Close the current applet panel and refresh the row band.
    pub fn close_open_panel(&mut self, now_ms: f64) -> Option<String> {
        let name = self.panel_hub.close_open_panel()?;
        self.row.set_panel_open(&name, false);
        self.row.detach_panel(&name);
        self.panel_auto_close
            .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        self.router
            .settle_band(&self.row, &self.typed_config, now_ms);
        Some(name)
    }

    fn close_overflow_panel(&mut self, now_ms: f64) {
        self.row.set_overflow_panel_open(false, now_ms);
        self.clock.panel_toggled = false;
        self.row.end_reveal(now_ms);
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
    }

    /// Earliest timer deadline for the shared loop wait.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let now = self.host_now_ms as f64;
        let mut deadlines: Vec<u64> = Vec::new();
        if let Some(deadline) = self.clock_deadline_ms {
            deadlines.push(deadline);
        }
        if self.typed_config.appearance.clock.enabled
            && let Some(deadline) = self.clock_timeline.next_deadline_ms()
        {
            deadlines.push(deadline);
        }
        if let Some(deadline) = self.fade.deadline_ms()
            && !self.fade.is_done(now)
        {
            deadlines.push(deadline.ceil().max(0.0) as u64);
        }
        for deadline in [
            self.router.next_deadline_ms(),
            self.panel_auto_close.deadline_ms(),
            self.row.next_deadline_ms(),
        ]
        .into_iter()
        .flatten()
        {
            if deadline.is_finite() {
                deadlines.push(deadline.ceil().max(0.0) as u64);
            }
        }
        deadlines.into_iter().min()
    }

    fn clock_is_active(&self) -> bool {
        self.row.is_move_mode()
            || self.row.is_revealed()
            || self.clock.panel_toggled
            || self.clock.cursor_in_overflow
    }

    /// Advance clock, fade, input and row timers using the system clock.
    pub fn tick(&mut self, now_ms: u64) {
        self.tick_with_clock(now_ms, None);
    }

    /// Advance all dock timers for `now_ms`, optionally stamping `wall`.
    pub fn tick_with_clock(&mut self, now_ms: u64, wall: Option<DialTime>) {
        let now = now_ms as f64;
        self.host_now_ms = now_ms;
        if self.typed_config.appearance.clock.enabled {
            if self
                .clock_deadline_ms
                .is_some_and(|deadline| now_ms >= deadline)
            {
                self.clock_timeline
                    .stamp(wall.unwrap_or_else(wall_dial_time));
                let interval = self.typed_config.timing.clock_tick_ms.max(1.0) as u64;
                self.clock_deadline_ms = Some(now_ms.saturating_add(interval));
            }
            let active = self.clock_is_active();
            let mut state = self.clock_timeline.advance(now, active, &self.typed_config);
            state.panel_toggled = self.clock.panel_toggled;
            state.cursor_in_overflow = self.clock.cursor_in_overflow;
            self.clock = state;
        } else {
            self.clock_deadline_ms = None;
        }
        let routed = self.router.tick(&self.row, &self.typed_config, now);
        self.apply_route_events(routed, now);
        if self.panel_auto_close.tick(now) && self.panel_hub.is_open() {
            self.close_open_panel(now);
        }
        let action = self.row.tick(now);
        self.apply_row_action(action, now);
    }

    fn apply_row_action(&mut self, action: RowAction, now_ms: f64) {
        match action {
            RowAction::None => {}
            RowAction::Collapse => {
                self.row.complete_session(now_ms);
                self.router
                    .settle_band(&self.row, &self.typed_config, now_ms);
            }
            RowAction::RebuildDock => {
                if let Some(position) = self.row.move_snap_pos().map(ToString::to_string) {
                    self.state.set_position(&position);
                }
                self.rebuild_row();
            }
            RowAction::ExitMoveMode => {
                self.router.set_band_frozen(false);
                self.router
                    .settle_band(&self.row, &self.typed_config, now_ms);
            }
        }
    }

    pub fn focused_window(&self) -> Option<WindowId> {
        self.focused_window
    }

    pub fn output_origin(&self) -> (i32, i32) {
        self.output_origin
    }

    pub fn output_ids(&self) -> Vec<OutputId> {
        self.outputs.keys().copied().collect()
    }

    pub fn configured_window_count(&self) -> usize {
        self.configured_windows.len()
    }

    pub fn input_focused(&self) -> bool {
        self.router.focused
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::DockApp;
    use crate::state::OverflowMode;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_app::{AppEnv, AppIdentity, OutputEvent, OutputId};
    use tinshell_paths::{MapEnv, Paths};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn app(name: &str) -> DockApp {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-dock-host-{}-{name}-{n}",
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
        DockApp::mount(
            AppEnv {
                identity: AppIdentity::development("dock", "dock"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    fn point_for(app: &DockApp, name: &str) -> (f64, f64) {
        let icon = app.typed_config.layout.icon_size;
        let slot = app.row.entry(name).unwrap().slot - app.router.band_start;
        let x = slot + icon / 2.0;
        let y = if app.row.geometry().grow_dir < 0 {
            app.typed_config.layout.pill_height - icon / 2.0
        } else {
            icon / 2.0
        };
        (x, y)
    }

    #[test]
    fn pointer_and_touch_window_events_route_through_input_router() {
        let mut app = app("route");
        app.apply_overflow_mode(OverflowMode::Show);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        let window = WindowId(1);
        let (x, y) = point_for(&app, "wifi");
        let routed = app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(0x110),
                source: RuntimeInputSource::Pointer,
                x,
                y,
            },
            100,
        );
        assert!(
            routed
                .iter()
                .any(|event| matches!(event, RouteEvent::PressOpen { name, .. } if name == "wifi"))
        );
        assert_eq!(app.panel_hub.current(), Some("wifi"));
        assert!(app.row.entry("wifi").unwrap().panel_open);
        assert_eq!(app.panel_auto_close.deadline_ms(), None);

        app.close_open_panel(100.0);
        let touched = app.handle_window_event(
            &WindowEvent::Touch {
                window,
                phase: TouchPhase::Down,
                id: 4,
                x,
                y,
            },
            200,
        );
        assert!(touched.iter().any(|event| matches!(
            event,
            RouteEvent::PressOpen {
                origin: PanelOrigin::Touch,
                ..
            }
        )));
        assert_eq!(app.panel_auto_close.timer_delay_ms(), Some(5000.0));
        app.tick(5200);
        assert!(!app.panel_hub.is_open());
        assert!(app.row.entry("wifi").is_some());
    }

    #[test]
    fn focus_loss_cancels_pending_enter_open_and_focus_is_tracked() {
        let mut app = app("focus");
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        let (x, y) = point_for(&app, "wifi");
        app.handle_window_event(
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: true,
            },
            0,
        );
        assert!(app.input_focused());
        assert_eq!(app.focused_window(), Some(WindowId(1)));
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x,
                y,
            },
            10,
        );
        assert_eq!(app.router.next_deadline_ms(), Some(70.0));
        app.handle_window_event(
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: false,
            },
            20,
        );
        assert!(!app.input_focused());
        assert_eq!(app.router.next_deadline_ms(), None);
        app.tick(200);
        assert!(!app.panel_hub.is_open());
    }

    #[test]
    fn output_events_update_logical_screen_size_origin_and_rotation() {
        let mut app = app("output");
        let info = OutputInfo {
            id: OutputId(1),
            x: 1920,
            y: 120,
            mode_width: 3840,
            mode_height: 2160,
            scale: 2,
            transform: OutputTransform::Normal,
            ..OutputInfo::default()
        };
        app.handle_runtime_event(RuntimeEvent::Output(OutputEvent { output: info }), 0);
        assert_eq!(app.screen_size, (1920.0, 1080.0));
        assert_eq!(app.row.screen_size(), (1920.0, 1080.0));
        assert_eq!(app.output_origin(), (1920, 120));
        assert_eq!(app.output_ids(), vec![OutputId(1)]);

        let rotated = OutputInfo {
            id: OutputId(1),
            x: 0,
            y: 0,
            mode_width: 2880,
            mode_height: 1800,
            scale: 2,
            transform: OutputTransform::Rotate90,
            ..OutputInfo::default()
        };
        app.handle_runtime_event(RuntimeEvent::Output(OutputEvent { output: rotated }), 0);
        assert_eq!(app.screen_size, (900.0, 1440.0));
    }

    #[test]
    fn clock_and_fade_timers_advance_on_tick_deadlines() {
        let mut app = app("timers");
        app.tick_with_clock(0, Some(DialTime::fixed(8, 9, 10)));
        assert_eq!(app.clock.time.hh, "08");
        assert_eq!(app.clock.time.mm, "09");
        assert_eq!(app.clock.time.second, 10);
        assert_eq!(app.clock_deadline_ms, Some(1000));
        app.tick_with_clock(999, Some(DialTime::fixed(8, 9, 11)));
        assert_eq!(app.clock.time.second, 10);
        app.tick_with_clock(1000, Some(DialTime::fixed(8, 9, 11)));
        assert_eq!(app.clock.time.second, 11);

        app.fade_out(1000.0);
        assert_eq!(app.next_deadline_ms(), Some(1200));
        app.tick_with_clock(1200, Some(DialTime::fixed(8, 9, 11)));
        assert_eq!(app.opacity(1200.0), 0.0);
    }

    #[test]
    fn service_hooks_cap_wait_and_run_deferred_enter_open() {
        let mut app = app("hooks");
        app.apply_overflow_mode(OverflowMode::Show);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        let (x, y) = point_for(&app, "wifi");
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x,
                y,
            },
            0,
        );
        let mut service = app.service().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !service.state.panel_hub.is_open() && std::time::Instant::now() < deadline {
            let _ = service.poll(None).unwrap();
        }
        assert_eq!(service.state.panel_hub.current(), Some("wifi"));
        assert!(service.state.host_now_ms >= 60);
    }
}
