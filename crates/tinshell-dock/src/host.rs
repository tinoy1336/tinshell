//! Runtime event routing for the dock: input, focus, outputs and timers.

use std::time::{SystemTime, UNIX_EPOCH};

use cairo::ImageSurface;
use serde_json::Value;
use tinshell_app::{
    InputSource as RuntimeInputSource, OutputEvent, OutputId, OutputInfo, OutputTransform,
    PointerKind, RuntimeEvent, ServiceHooks, TouchPhase, WindowApplication, WindowBinding,
    WindowEvent, WindowId, event_window,
};
use tinshell_ui::InputSource;
use tinshell_ui::{HeadlessSurface, RenderTarget};
use tinshell_window::{Anchors, ContentExtent, InputRegion, WindowSpec};

use crate::app::DockApp;
use crate::applet_live::StepAction;
use crate::clock::DialTime;
use crate::input::{PanelOrigin, RouteEvent};
use crate::live::PanelOpenOutcome;
use crate::row::RowAction;

const PRIMARY_POINTER_BUTTON: u32 = 0x110;
const MOVE_DOUBLE_PRESS_MS: f64 = 400.0;

fn map_axis_source(source: tinshell_app::AxisSource) -> tinshell_ui::scroll::ScrollSource {
    match source {
        tinshell_app::AxisSource::Wheel => tinshell_ui::scroll::ScrollSource::Wheel,
        tinshell_app::AxisSource::Finger => tinshell_ui::scroll::ScrollSource::Finger,
        tinshell_app::AxisSource::Continuous => tinshell_ui::scroll::ScrollSource::Continuous,
        tinshell_app::AxisSource::Unknown => tinshell_ui::scroll::ScrollSource::Unknown,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum MoveExitCause {
    Timeout,
    Pointer { x: f64, y: f64 },
    Touch,
    Explicit,
}

fn full_input_region(width: f64, height: f64) -> InputRegion {
    crate::panels::menu_input_region(tinshell_draw::Rect::new(0.0, 0.0, width, height))
}

/// Role of a hosted layer window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockWindowRole {
    Pill,
    Menu,
    Corner,
}

/// Logical output size in surface coordinates at an explicit scale.
pub fn logical_output_size_at_scale(info: &OutputInfo, scale: f64) -> Option<(f64, f64)> {
    if info.mode_width == 0 || info.mode_height == 0 {
        return None;
    }
    let rotated = matches!(
        info.transform,
        OutputTransform::Rotate90
            | OutputTransform::Rotate270
            | OutputTransform::Flipped90
            | OutputTransform::Flipped270
    );
    let (width, height) = if rotated {
        (info.mode_height, info.mode_width)
    } else {
        (info.mode_width, info.mode_height)
    };
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else if info.scale > 0 {
        info.scale as f64
    } else {
        1.0
    };
    Some((f64::from(width) / scale, f64::from(height) / scale))
}

/// Logical output size in surface coordinates. Prefers the compositor
/// zxdg_output_v1 logical size when present, which covers transform changes
/// that Hyprland applies through soft monitor rules without wl_output.done.
pub fn logical_output_size(info: &OutputInfo) -> Option<(f64, f64)> {
    if let (Some(width), Some(height)) = (info.logical_width, info.logical_height)
        && width.is_finite()
        && height.is_finite()
        && width > 0.0
        && height > 0.0
    {
        return Some((width, height));
    }
    let scale = if info.scale > 0 {
        info.scale as f64
    } else {
        1.0
    };
    logical_output_size_at_scale(info, scale)
}

/// Wall-clock reading in the system's local timezone.
pub fn wall_dial_time() -> DialTime {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    wall_dial_time_at(seconds)
}

/// Local dial reading for an epoch second, using the system TZif offset.
pub fn wall_dial_time_at(seconds: i64) -> DialTime {
    let offset = i64::from(tinshell_app::localtime::local_offset_seconds(seconds));
    DialTime::from_local_epoch(seconds, offset)
}

impl WindowApplication for DockApp {
    fn window_bindings_revision(&self) -> Option<u64> {
        Some(self.bindings_revision)
    }

    fn output_event(&mut self, event: &OutputEvent) {
        self.handle_output_event(event.clone());
        self.deadline_cache = Some(0);
        self.bindings_revision = self.bindings_revision.wrapping_add(1);
    }

    fn window_content_extent(&self, _key: &str) -> Option<ContentExtent> {
        None
    }

    fn window_content_generation(&self, key: &str) -> u64 {
        if key == "menu" {
            self.menu_content_generation
        } else {
            0
        }
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        let specs = self.layer_specs();
        let mut bindings = Vec::with_capacity(specs.len());
        for (index, spec) in specs.into_iter().enumerate() {
            let key = match index {
                0 => "pill",
                1 => "menu",
                _ => "corner",
            };
            let region = match index {
                0 => crate::surface::surface_input_region(
                    &self.router,
                    &self.row,
                    &self.typed_config,
                ),
                1 => match self.menus.open {
                    Some(crate::app::MenuKind::ScreengrabCapture) => {
                        let overlay = self.capture_overlay_geometry();
                        full_input_region(overlay.width, overlay.height)
                    }
                    Some(_) => match self.menus.panel_rect {
                        Some(rect) => crate::panels::menu_input_region(rect),
                        None => InputRegion::new(),
                    },
                    None => InputRegion::new(),
                },
                _ => {
                    if self.row.panel_open_set().is_empty() {
                        InputRegion::new()
                    } else {
                        full_input_region(crate::panels::CORNER_SIZE, crate::panels::CORNER_SIZE)
                    }
                }
            };
            bindings.push(WindowBinding::new(key, WindowSpec::layer(spec)).input_region(region));
        }
        bindings
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        if key != "menu" {
            return tinshell_ui::CursorRole::Default;
        }
        let Some(open) = self.menus.open else {
            return tinshell_ui::CursorRole::Default;
        };
        if open == crate::app::MenuKind::ScreengrabCapture {
            return tinshell_ui::CursorRole::Default;
        }
        let Some(model) = self.live_menu_model() else {
            return tinshell_ui::CursorRole::Default;
        };
        let rows = model.rows;
        let panel = crate::menu::shell_menu_panel(&self.typed_config, &rows)
            .unwrap_or(tinshell_draw::Rect::new(0.0, 0.0, 320.0, 296.0));
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
        let row_width = self.menu_row_width(rows.len(), panel);
        let viewport_left = panel.x + crate::menu::MENU_PAD;
        if x < viewport_left
            || x > viewport_left + row_width
            || y < clip_top
            || y > clip_top + inner_h
        {
            return tinshell_ui::CursorRole::Default;
        }
        let offset = y - clip_top + self.menus.scroll;
        if offset < 0.0 {
            return tinshell_ui::CursorRole::Default;
        }
        let index = (offset / crate::menu::ROW_HEIGHT).floor() as usize;
        let Some(row) = rows.get(index) else {
            return tinshell_ui::CursorRole::Default;
        };
        let row_rect = tinshell_draw::Rect::new(
            viewport_left,
            clip_top + index as f64 * crate::menu::ROW_HEIGHT - self.menus.scroll,
            row_width,
            crate::menu::ROW_HEIGHT,
        );
        match &row.kind {
            crate::menu::RowKind::Entry { label, .. } => {
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(1, 1) else {
                    return tinshell_ui::CursorRole::Default;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let field = crate::menu::inline_entry_field_rect(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    label,
                );
                tinshell_ui::text_input_cursor_at(field, x, y)
            }
            crate::menu::RowKind::PasswordEntry { .. } => {
                let field = crate::menu::password_entry_field_rect(row_rect, &self.typed_config);
                tinshell_ui::text_input_cursor_at(field, x, y)
            }
            _ => tinshell_ui::CursorRole::Default,
        }
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let role = match key {
            "pill" => DockWindowRole::Pill,
            "menu" => DockWindowRole::Menu,
            "corner" => DockWindowRole::Corner,
            _ => return,
        };
        self.register_window(event_window(event), role);
        let now_ms = self.current_host_now_ms();
        let _ = self.handle_window_event(event, now_ms);
        self.deadline_cache = Some(0);
    }

    fn render_window(
        &mut self,
        _key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if _key == "pill" {
            if self.scene_dirty {
                self.refresh_live_samples();
            }
            let mut scene = crate::render::DockScene::from_row_in_band(
                &self.typed_config,
                &self.row,
                &self.clock,
                &self.samples,
                self.router.band_start,
                self.router.band_len,
            );
            scene.width = f64::from(width.max(1));
            scene.height = f64::from(height.max(1));
            scene.opacity = self.opacity(self.current_host_now_ms() as f64);
            return crate::render::render_scene_surface(&scene, scale)
                .map_err(|error| error.to_string());
        }
        if _key == "menu"
            && let Some(kind) = self.menus.active_kind()
        {
            let opacity = self.menus.opacity(self.host_now_ms as f64);
            if kind == crate::app::MenuKind::ScreengrabCapture {
                let overlay = self.capture_overlay_geometry();
                return crate::menu::render_capture_overlay_surface(
                    &self.typed_config,
                    overlay.width,
                    overlay.height,
                    scale,
                    opacity,
                )
                .map_err(|error| error.to_string());
            }
            if let Some(model) = self.menu_model_for(kind)
                && !model.rows.is_empty()
            {
                let panel = crate::menu::shell_menu_panel(&self.typed_config, &model.rows)
                    .unwrap_or_else(|_| {
                        tinshell_draw::Rect::new(
                            0.0,
                            0.0,
                            f64::from(width.max(1)),
                            f64::from(height.max(1)),
                        )
                    });
                return crate::menu::render_menu_surface_in(
                    &self.typed_config,
                    &model.rows,
                    panel,
                    self.menus.scroll,
                    scale,
                    model.spinner_angle,
                    &self.menus.scrollbar,
                    opacity,
                )
                .map_err(|error| error.to_string());
            }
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
            .with_tick(|app, now_ms| app.host_tick(now_ms))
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
        self.select_output_if_needed();
        self.refresh_output();
    }

    pub fn handle_output_event(&mut self, event: OutputEvent) {
        match event.change {
            tinshell_app::event::OutputChange::Removed => {
                self.outputs.remove(&event.output.id);
            }
            _ => {
                self.outputs.insert(event.output.id, event.output);
            }
        }
        self.select_output_if_needed();
        self.refresh_output();
    }

    fn select_output_if_needed(&mut self) {
        if self
            .selected_output
            .is_some_and(|id| self.outputs.contains_key(&id))
        {
            return;
        }
        // OutputInfo has no focused/primary flag yet. Prefer the output at the
        // layout origin, then the largest logical area, then the lowest id.
        self.selected_output = self
            .outputs
            .iter()
            .filter_map(|(&id, info)| {
                let (width, height) = logical_output_size(info)?;
                let origin_rank = if info.x == 0 && info.y == 0 { 0u8 } else { 1 };
                let area = width * height;
                Some((origin_rank, -area, id.0, id))
            })
            .min_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(_, _, _, id)| id);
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
            self.pin_allocation_band(now);
            self.move_pointer_down = false;
            self.move_drag_origin = None;
            self.move_last_press_ms = None;
            self.clear_hover_state(now);
            self.router.clear_touch_press();
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        } else {
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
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
        if !matches!(event, WindowEvent::Configure { .. }) {
            self.scene_dirty = true;
        }
        let now = now_ms as f64;
        self.host_now_ms = now_ms;
        match event {
            WindowEvent::Configure {
                window,
                width,
                height,
            } => {
                self.configured_windows.insert(*window);
                if self.window_role(*window) == Some(DockWindowRole::Pill) {
                    self.configured_pill_size = Some((*width, *height));
                    let events = self.flush_deferred_pill_layout(now);
                    self.apply_route_events(events, now);
                }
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
                    self.close_menu(self.host_now_ms);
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
                ..
            } => {
                let role = self.window_role(*window);
                let source = match source {
                    RuntimeInputSource::Pointer => InputSource::Pointer,
                    RuntimeInputSource::Touch => InputSource::Touch,
                };
                if role == Some(DockWindowRole::Pill) && source == InputSource::Touch {
                    match kind {
                        PointerKind::Press(PRIMARY_POINTER_BUTTON) => {
                            self.set_touch_hold(i32::MIN, true, now)
                        }
                        PointerKind::Release(PRIMARY_POINTER_BUTTON) => {
                            self.set_touch_hold(i32::MIN, false, now)
                        }
                        _ => {}
                    }
                }
                if role == Some(DockWindowRole::Corner) {
                    if matches!(kind, PointerKind::Press(PRIMARY_POINTER_BUTTON)) {
                        self.corner_cancel(now);
                    }
                    return Vec::new();
                }
                if role == Some(DockWindowRole::Menu) {
                    self.handle_menu_pointer(kind, *x, *y, source, now);
                    return Vec::new();
                }
                if role != Some(DockWindowRole::Pill) {
                    return Vec::new();
                }
                if self.handle_move_pointer(kind, *x, *y, now) {
                    return Vec::new();
                }
                if self.handle_panel_pointer(kind, *x, *y, source, now) {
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
                    PointerKind::Press(_)
                    | PointerKind::Release(_)
                    | PointerKind::Axis { .. }
                    | PointerKind::ScrollAxis { .. } => Vec::new(),
                };
                self.apply_route_events(events, now)
            }
            WindowEvent::Touch {
                window,
                phase,
                id,
                x,
                y,
            } => {
                let role = self.window_role(*window);
                if role == Some(DockWindowRole::Pill) {
                    match phase {
                        TouchPhase::Down => self.set_touch_hold(*id, true, now),
                        TouchPhase::Up | TouchPhase::Cancel => self.set_touch_hold(*id, false, now),
                        TouchPhase::Motion => {}
                    }
                }
                if role == Some(DockWindowRole::Corner) {
                    if *phase == TouchPhase::Down {
                        self.corner_cancel(now);
                    }
                    return Vec::new();
                }
                if role == Some(DockWindowRole::Menu) {
                    if *phase == TouchPhase::Down {
                        self.handle_menu_pointer(
                            &PointerKind::Press(PRIMARY_POINTER_BUTTON),
                            *x,
                            *y,
                            InputSource::Touch,
                            now,
                        );
                        self.menus.text_drag = None;
                    }
                    return Vec::new();
                }
                if role != Some(DockWindowRole::Pill) {
                    return Vec::new();
                }
                if self.handle_move_touch(phase, *x, *y, now) {
                    return Vec::new();
                }
                if self.handle_panel_touch(phase, *x, *y, now) {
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
                utf8,
                pressed,
                modifiers,
                ..
            } => {
                if *pressed && let Some(keysym) = *keysym {
                    if self.menu_key_with(keysym, *modifiers, utf8.as_deref()) {
                        return Vec::new();
                    }
                    if keysym == 0xff1b && self.window_role(*window).is_some() {
                        self.close_keyboard_dismiss(now);
                    }
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn touch_hold_active(&self) -> bool {
        !self.touch_holds.is_empty()
    }

    fn set_touch_hold(&mut self, id: i32, held: bool, now: f64) {
        let changed = if held {
            self.touch_holds.insert(id)
        } else {
            self.touch_holds.remove(&id)
        };
        if !changed {
            return;
        }
        let active = self.touch_hold_active();
        self.panel_auto_close.set_touch_held(active, now);
        if active {
            if let Some(name) = self.panel_hub.current().map(str::to_string) {
                self.live.cancel_leave(&name);
            }
            if let Some(name) = self.live.active_panel_name() {
                self.live.cancel_leave(&name);
            }
        }
    }

    fn corner_cancel(&mut self, now: f64) {
        if self.row.is_move_mode() {
            self.cancel_move_mode(now.max(0.0) as u64);
            return;
        }
        if self.panel_hub.is_open() {
            self.begin_close_open_panel(now);
        }
        if self.row.is_overflow_panel_open() {
            self.close_overflow_panel(now);
        }
        self.close_menu(self.host_now_ms);
    }

    /// Exit move mode from a cancel command, rebuilding if the placement changed.
    pub(crate) fn cancel_move_mode(&mut self, now_ms: u64) {
        if !self.row.is_move_mode() {
            return;
        }
        let action = self.row.commit_move();
        self.apply_row_action_with_exit(action, now_ms as f64, MoveExitCause::Explicit);
        self.update_clock_readouts(now_ms);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }

    fn close_keyboard_dismiss(&mut self, now: f64) {
        if self.menus.open.is_some() {
            self.close_menu(self.host_now_ms);
            return;
        }
        self.corner_cancel(now);
    }

    fn poll_open_menu(&mut self, now_ms: u64) -> bool {
        let (key, poll_key) = match self.menus.open {
            Some(crate::app::MenuKind::Wifi) => ("wifiMenu", "wifi"),
            Some(crate::app::MenuKind::Bluetooth) => ("bluetoothMenu", "bluetooth"),
            _ => return false,
        };
        let deadline = self.backend_poll_deadlines.get(key).copied().unwrap_or(0);
        if now_ms < deadline {
            return false;
        }
        self.refresh_open_menu();
        let interval_ms = self
            .typed_config
            .timing
            .poll
            .get(key)
            .or_else(|| self.typed_config.timing.poll.get(poll_key))
            .copied()
            .unwrap_or(2000.0)
            .ceil()
            .max(1.0) as u64;
        self.backend_poll_deadlines
            .insert(key.to_string(), now_ms.saturating_add(interval_ms));
        self.sync_menu_panel();
        self.refresh_live_samples();
        true
    }

    /// A wifi, bluetooth or capture panel pinned open by its own GUI menu
    /// ignores pointer-leave and tablet/touch auto-close until that menu closes.
    fn panel_pinned_by_menu(&self, name: &str) -> bool {
        self.menus.option_pin.as_deref() == Some(name) || self.menu_open_pins_applet(name)
    }

    fn menu_open_pins_applet(&self, name: &str) -> bool {
        match name {
            "wifi" => self.menus.open == Some(crate::app::MenuKind::Wifi),
            "bluetooth" => self.menus.open == Some(crate::app::MenuKind::Bluetooth),
            "screengrab" => matches!(
                self.menus.open,
                Some(
                    crate::app::MenuKind::ScreengrabCapture
                        | crate::app::MenuKind::ScreengrabSettings
                )
            ),
            _ => false,
        }
    }

    fn step_selection_pins_menu(&self, key: &str, selected: usize) -> bool {
        if self.menu_open_pins_applet(key) {
            return true;
        }
        match (key, selected) {
            ("wifi" | "bluetooth", 3) => true,
            ("screengrab", 0 | 3) => true,
            ("screengrab", 1) => !self.models.screengrab.recording,
            _ => false,
        }
    }

    fn prune_menu_option_pin(&mut self) {
        let Some(key) = self.menus.option_pin.clone() else {
            return;
        };
        if !self
            .models
            .step_live(&key)
            .is_some_and(|step| step.is_animating())
        {
            self.menus.option_pin = None;
        }
    }

    /// Apply routed row events to panel, reveal and clock state, returning the
    /// events for applet consumers.
    pub fn apply_route_events(&mut self, events: Vec<RouteEvent>, now_ms: f64) -> Vec<RouteEvent> {
        for event in &events {
            match event {
                RouteEvent::HoverEnter(name) => {
                    self.row.cursor_enter(name, now_ms);
                    self.live.cancel_leave(name);
                    if name == "overflow" {
                        self.clock.cursor_in_overflow = true;
                    }
                }
                RouteEvent::HoverLeave(name) => {
                    self.row.cursor_leave(name, now_ms);
                    if name == "overflow" {
                        self.clock.cursor_in_overflow = false;
                    }
                    if !self.panel_pinned_by_menu(name) && !self.touch_hold_active() {
                        self.live.schedule_leave(
                            name,
                            now_ms,
                            self.typed_config.timing.leave_grace,
                        );
                    }
                }
                RouteEvent::Leave(name) => {
                    self.row.cursor_leave(name, now_ms);
                    if name == "overflow" {
                        self.clock.cursor_in_overflow = false;
                    }
                    if !self.panel_pinned_by_menu(name) && !self.touch_hold_active() {
                        self.live.schedule_leave(
                            name,
                            now_ms,
                            self.typed_config.timing.leave_grace,
                        );
                    }
                }
                RouteEvent::Enter(name) => {
                    self.row.note_interaction(name, now_ms);
                    self.live.cancel_leave(name);
                    self.open_panel_from_route(name, PanelOrigin::Pointer, now_ms, false);
                }
                RouteEvent::Motion(name) => {
                    self.row.note_interaction(name, now_ms);
                    self.live.cancel_leave(name);
                    if self.live.is_closing(name) && !self.row.is_move_mode() {
                        self.open_panel_from_route(name, PanelOrigin::Pointer, now_ms, false);
                    }
                }
                RouteEvent::PressOpen {
                    name,
                    origin,
                    from_touch,
                    ..
                } => {
                    if *from_touch {
                        self.row.cursor_leave(name, now_ms);
                        if name == "overflow" {
                            self.clock.cursor_in_overflow = false;
                        }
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
        if name == "lockSession" {
            let config = self.typed_config.clone();
            self.models.refresh_group(
                &mut self.backend,
                &config,
                "lockSession",
                now_ms.max(0.0) as u64,
                None,
                None,
            );
        }
        if !toggle
            && let Some(current) = self.panel_hub.current()
            && current != name
            && self.panel_pinned_by_menu(current)
        {
            return;
        }
        if name == "overflow" {
            if self.row.is_overflow_panel_open() {
                if toggle {
                    self.close_overflow_panel(now_ms);
                } else if self.live.is_closing("overflow") {
                    let config = self.typed_config.clone();
                    let outcome = self.live.open_panel("overflow", origin, now_ms, &config);
                    self.row.set_overflow_panel_open(true, now_ms);
                    self.row.set_panel_open("overflow", true);
                    self.clock.panel_toggled = true;
                    self.panel_hub.set_origin(origin);
                    self.panel_auto_close.set_panel_state(true, origin, now_ms);
                    if outcome == PanelOpenOutcome::Reopened {
                        self.apply_panel_growth("overflow");
                    }
                    self.router
                        .recompute_band(&self.row, &self.typed_config, now_ms);
                    self.refresh_live_samples();
                    return;
                } else {
                    self.live.cancel_leave("overflow");
                }
                return;
            }
            let config = self.typed_config.clone();
            if self.panel_hub.is_open() {
                self.panel_hub.close_open_panel();
                self.panel_auto_close
                    .set_panel_state(false, PanelOrigin::Pointer, now_ms);
                self.models.pointer_drag = None;
            }
            let mode_step = match self.row.mode() {
                crate::state::OverflowMode::Hide => 0,
                crate::state::OverflowMode::Show => 1,
                crate::state::OverflowMode::Auto => 2,
            };
            self.models.overflow.set_direct(mode_step);
            self.row.set_overflow_panel_open(true, now_ms);
            self.row.set_panel_open("overflow", true);
            self.clock.panel_toggled = true;
            self.panel_hub.set_origin(origin);
            self.panel_auto_close.set_panel_state(true, origin, now_ms);
            self.live.open_panel("overflow", origin, now_ms, &config);
            self.apply_panel_growth("overflow");
            if self.row.begin_reveal(now_ms)
                && let Some((start, end)) =
                    self.row.revealed_band(self.typed_config.layout.icon_size)
            {
                self.router.provision_band(start, end, now_ms);
            }
            self.router
                .recompute_band(&self.row, &self.typed_config, now_ms);
            self.refresh_live_samples();
            return;
        }
        if self.panel_hub.current() == Some(name) {
            self.row.note_interaction(name, now_ms);
            let config = self.typed_config.clone();
            let outcome = self.live.open_panel(name, origin, now_ms, &config);
            if origin == PanelOrigin::Touch {
                self.panel_hub.set_origin(PanelOrigin::Touch);
                self.panel_auto_close
                    .set_panel_state(true, PanelOrigin::Touch, now_ms);
            }
            if outcome == PanelOpenOutcome::Reopened {
                self.apply_panel_growth(name);
            }
            self.refresh_live_samples();
            return;
        }
        let _ = self.panel_hub.open_panel(name, origin);
        self.row.set_panel_open(name, true);
        let config = self.typed_config.clone();
        self.live.open_panel(name, origin, now_ms, &config);
        self.begin_model_panel(name);
        self.sync_panel_growths();
        self.panel_auto_close.set_panel_state(true, origin, now_ms);
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
        self.refresh_live_samples();
    }

    /// Panel opened: seed continuous model panels at their target value.
    pub fn begin_model_panel(&mut self, name: &str) {
        match name {
            "battery" => self.models.battery.slider.begin_open(),
            "workspaces" => self.models.workspaces.slider.begin_open(),
            _ => {}
        }
    }

    /// Start the closing timeline for the open panel. Teardown stays deferred
    /// until the cubic ease-in close reaches zero growth.
    pub fn begin_close_open_panel(&mut self, now_ms: f64) {
        let Some(name) = self.panel_hub.current().map(str::to_string) else {
            return;
        };
        self.models.pointer_drag = None;
        let config = self.typed_config.clone();
        if self.live.panel.name.as_deref() != Some(name.as_str()) || self.live.panel.closing {
            return;
        }
        self.live
            .panel
            .start_close(now_ms, config.timing.pill_anim.max(0.0));
        if !self.live.panel.is_animating() {
            self.close_open_panel(now_ms);
            return;
        }
        self.sync_panel_growths();
        self.refresh_live_samples();
    }

    /// Close the current applet panel and refresh the row band.
    pub fn close_open_panel(&mut self, now_ms: f64) -> Option<String> {
        let name = self.panel_hub.close_open_panel()?;
        let config = self.typed_config.clone();
        self.live.clear_panel(&name, now_ms, &config);
        match name.as_str() {
            "battery" => self.models.battery.slider.on_panel_closed(),
            "workspaces" => self.models.workspaces.slider.on_panel_closed(),
            _ => {}
        }
        self.row.set_panel_open(&name, false);
        self.row.detach_panel(&name);
        self.row.end_reveal(now_ms);
        self.panel_auto_close
            .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        self.router
            .settle_band(&self.row, &self.typed_config, now_ms);
        self.models.pointer_drag = None;
        self.refresh_live_samples();
        Some(name)
    }

    fn finish_retired_panel(&mut self, name: &str, now_ms: f64) {
        let config = self.typed_config.clone();
        self.live.clear_panel(name, now_ms, &config);
        match name {
            "battery" => self.models.battery.slider.on_panel_closed(),
            "workspaces" => self.models.workspaces.slider.on_panel_closed(),
            _ => {}
        }
        self.row.set_panel_open(name, false);
        self.row.detach_panel(name);
        self.row.end_reveal(now_ms);
        self.refresh_live_samples();
    }

    /// Apply live hide/deactivate/attention rules from the applet models.
    pub fn sync_model_visibility(&mut self) -> Vec<RouteEvent> {
        let models = &self.models;
        if models.tablet_seeded {
            let deactivated = !models.tablet;
            if deactivated {
                self.row.clear_deferred_reconcile();
                self.row.set_applet_deactivated("workspaces", true);
                self.row.set_applet_deactivated("keyboard", true);
            } else if !self.row.is_revealed() && self.configured_pill_size.is_some() {
                self.row.stage_applet_deactivated("workspaces", false);
                self.row.stage_applet_deactivated("keyboard", false);
            } else {
                self.row.set_applet_deactivated("workspaces", false);
                self.row.set_applet_deactivated("keyboard", false);
            }
        }
        self.row.set_applet_hidden("lockSession", true);
        self.row.set_applet_hidden("power", true);
        self.row.set_applet_hidden("wifi", models.wifi.hidden);
        self.row
            .set_applet_hidden("bluetooth", models.bluetooth.hidden);
        self.row
            .set_applet_hidden("screengrab", models.screengrab.hidden);
        self.row.set_applet_hidden("media", models.media.hidden);
        self.row
            .set_applet_attention("screengrab", models.screengrab.attention);
        let now = self.host_now_ms as f64;
        self.sync_applet_visibility();
        let allow_shrink = !self.row.is_revealed()
            && !self.row.is_revealing()
            && !self.row.is_animating()
            && !self.row.is_move_mode();
        self.refresh_allocation_band(now, allow_shrink);
        let mut settled = if self.row.is_revealing() || self.row.is_animating() {
            self.router
                .recompute_band(&self.row, &self.typed_config, now);
            Vec::new()
        } else {
            self.router.settle_band(&self.row, &self.typed_config, now)
        };
        settled.extend(self.flush_deferred_pill_layout(now));
        settled
    }

    /// Start a staged visibility animation once the pill layer extent matches
    /// the requested allocation, so the first frame lands on the resized layer.
    fn flush_deferred_pill_layout(&mut self, now: f64) -> Vec<RouteEvent> {
        if !self.row.has_deferred_reconcile() {
            return Vec::new();
        }
        if self.configured_pill_size != Some(self.layer_specs()[0].wire_size()) {
            return Vec::new();
        }
        self.row.flush_deferred_reconcile(now);
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.router
            .recompute_band(&self.row, &self.typed_config, now);
        self.refresh_live_samples();
        self.router.settle_band(&self.row, &self.typed_config, now)
    }

    fn screengrab_resting_step(&self) -> usize {
        if self.models.screengrab.recording {
            1
        } else if self.menus.open == Some(crate::app::MenuKind::ScreengrabSettings) {
            3
        } else {
            0
        }
    }

    fn sync_power_step(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let dur = self.typed_config.timing.external_change.max(0.0);
        let step = &mut self.models.power.step;
        if (step.target).abs() > 0.001 || (step.display).abs() > 0.001 {
            step.start_external(0, now, dur);
        }
    }

    fn sync_lock_session_step(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let dur = self.typed_config.timing.external_change.max(0.0);
        let step = &mut self.models.lock_session.step;
        if (step.target).abs() > 0.001 || (step.display).abs() > 0.001 {
            step.start_external(0, now, dur);
        }
    }

    /// Keep the screengrab disc on the recording or settings slot while that
    /// state requires it, and return it to the default slot otherwise.
    pub(crate) fn sync_screengrab_step(&mut self, now_ms: u64) {
        let target = self.screengrab_resting_step();
        let now = now_ms as f64;
        let dur = self.typed_config.timing.external_change.max(0.0);
        let step = &mut self.models.screengrab.step;
        if (step.target - target as f64).abs() > 0.001
            || (step.display - target as f64).abs() > 0.001
        {
            step.start_external(target, now, dur);
        }
    }

    /// Run one selected step's action and apply its panel close rule.
    pub fn run_step_action(&mut self, key: &str, step: usize, now_ms: u64) {
        let config = self.typed_config.clone();
        let external = self.external.clone();
        let home = self.env.paths.home.clone();
        crate::applet_live::execute_step_action(
            &mut self.backend,
            &mut self.models,
            &config,
            key,
            step,
            now_ms,
            &external,
            &home,
        );
        let now = now_ms as f64;
        let panel_open = self.panel_hub.current() == Some(key);
        match key {
            "wifi" => {
                if step == 3 && panel_open {
                    if self.menus.open == Some(crate::app::MenuKind::Wifi) {
                        self.close_menu(now_ms);
                    } else {
                        let opened = self.menus.toggle_at(
                            crate::app::MenuKind::Wifi,
                            &config,
                            1,
                            config.appearance.menu.width,
                            now,
                        );
                        if opened {
                            self.prepare_menu(crate::app::MenuKind::Wifi, now_ms);
                        }
                    }
                }
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "wifi",
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
            }
            "bluetooth" => {
                if step == 3 && panel_open {
                    if self.menus.open == Some(crate::app::MenuKind::Bluetooth) {
                        self.close_menu(now_ms);
                    } else {
                        let opened = self.menus.toggle_at(
                            crate::app::MenuKind::Bluetooth,
                            &config,
                            1,
                            config.appearance.menu.width,
                            now,
                        );
                        if opened {
                            self.prepare_menu(crate::app::MenuKind::Bluetooth, now_ms);
                        }
                    }
                }
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "bluetooth",
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
            }
            "screengrab" => match step {
                0 if panel_open => {
                    self.toggle_capture_menu(false, now_ms);
                }
                1 => {
                    if self.models.screengrab.recording {
                        let _ = self.backend.call("screengrab", "stopRecording", &[]);
                        self.models.screengrab.recording = false;
                        self.models.screengrab.start_ms = None;
                        self.models.screengrab.hidden = true;
                        self.models.screengrab.attention = false;
                        self.capture_active = false;
                        self.sync_capture_visibility(now);
                    } else if panel_open {
                        self.toggle_capture_menu(true, now_ms);
                    }
                }
                2 => {}
                3 if panel_open => {
                    if self.menus.open == Some(crate::app::MenuKind::ScreengrabSettings) {
                        self.close_menu(now_ms);
                    } else {
                        self.menus.toggle_at(
                            crate::app::MenuKind::ScreengrabSettings,
                            &config,
                            1,
                            320.0,
                            now,
                        );
                        self.sync_open_menu_panel();
                    }
                }
                _ => {}
            },
            "lockSession" if matches!(step, 2 | 3) && panel_open => {
                self.begin_close_open_panel(now);
            }
            "overflow" => match step {
                0 => {
                    self.apply_overflow_mode_at(crate::state::OverflowMode::Hide, now_ms);
                    self.models.overflow.set_direct(0);
                }
                1 => {
                    self.apply_overflow_mode_at(crate::state::OverflowMode::Show, now_ms);
                    self.models.overflow.set_direct(1);
                }
                2 => {
                    self.apply_overflow_mode_at(crate::state::OverflowMode::Auto, now_ms);
                    self.models.overflow.set_direct(2);
                }
                3 => {
                    self.move_pointer_down = false;
                    self.move_drag_origin = None;
                    self.move_last_press_ms = None;
                    self.row.enter_move_mode(now_ms as f64);
                    self.router
                        .collapse_to_slot(&self.row, &self.typed_config, "overflow", now);
                    self.close_overflow_panel(now);
                }
                _ => {}
            },
            _ => {}
        }
        self.sync_screengrab_step(now_ms);
        self.sync_power_step(now_ms);
        self.sync_lock_session_step(now_ms);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }

    fn toggle_capture_menu(&mut self, video: bool, now_ms: u64) {
        if self.menus.open == Some(crate::app::MenuKind::ScreengrabCapture) {
            if self.menus.capture_video == video {
                self.close_menu(now_ms);
            } else {
                self.menus.capture_video = video;
            }
            return;
        }
        let opened = self.menus.toggle_at(
            crate::app::MenuKind::ScreengrabCapture,
            &self.typed_config,
            1,
            142.0,
            now_ms as f64,
        );
        if opened {
            self.menus.capture_video = video;
        }
    }

    fn close_overflow_panel(&mut self, now_ms: f64) {
        let config = self.typed_config.clone();
        if !self.panel_hub.is_open() {
            self.panel_auto_close
                .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        }
        if self.live.panel_open("overflow") {
            if !self.live.is_closing("overflow") {
                self.live
                    .panel
                    .start_close(now_ms, config.timing.pill_anim.max(0.0));
            }
            return;
        }
        self.finalize_overflow_close(now_ms);
    }

    fn finalize_overflow_close(&mut self, now_ms: f64) {
        if !self.panel_hub.is_open() {
            self.panel_auto_close
                .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        }
        self.row.set_panel_open("overflow", false);
        self.row.detach_panel("overflow");
        self.row.set_overflow_panel_open(false, now_ms);
        self.clock.panel_toggled = false;
        self.row.end_reveal(now_ms);
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
    }

    fn panel_open_at(&self, x: f64, y: f64) -> Option<String> {
        let current = self.panel_hub.current().map(str::to_string).or_else(|| {
            (self.row.is_overflow_panel_open() && self.live.panel_open("overflow"))
                .then(|| "overflow".to_string())
        })?;
        let (captured, hit) = self.router.capture_at(&self.row, &self.typed_config, x, y);
        (captured && hit.as_deref() == Some(current.as_str())).then_some(current)
    }

    fn menu_row_width(&self, rows_len: usize, panel: tinshell_draw::Rect) -> f64 {
        crate::menu::menu_row_width(&self.typed_config, rows_len, panel)
    }

    fn update_menu_scrollbar_pointer(
        &mut self,
        rows: &[crate::menu::Row],
        panel: tinshell_draw::Rect,
        x: f64,
        y: f64,
        pointer: bool,
        now: f64,
    ) {
        let overflow = crate::menu::menu_scrollbar_overflows(rows, panel);
        let hover = self.menus.scrollbar.hover_rect(panel);
        let near = pointer
            && overflow
            && x >= hover.x
            && x <= hover.right()
            && y >= hover.y
            && y <= hover.bottom();
        self.menus.scrollbar.set_pointer(near, near, now);
    }

    fn menu_scrollbar_enabled(&self) -> bool {
        self.menus.open.is_some_and(|kind| {
            kind != crate::app::MenuKind::ScreengrabCapture && self.menus.panel_rect.is_some()
        })
    }

    fn tick_menu_scrollbar(&mut self, now: f64) -> bool {
        if !self.menu_scrollbar_enabled() {
            return false;
        }
        let factor = self.menus.scrollbar.factor();
        let opacity = self.menus.scrollbar.opacity();
        self.menus.scrollbar.tick(now);
        (self.menus.scrollbar.factor() - factor).abs() > f64::EPSILON
            || (self.menus.scrollbar.opacity() - opacity).abs() > f64::EPSILON
    }

    fn advance_menu_flick(&mut self, now: f64) -> bool {
        if self.menus.open.is_none() || !self.menus.flick.is_active() {
            return false;
        }
        let Some(model) = self.live_menu_model() else {
            return false;
        };
        let rows = model.rows;
        let panel = match self.menus.panel_rect {
            Some(panel) => panel,
            None => match crate::menu::shell_menu_panel(&self.typed_config, &rows) {
                Ok(panel) => panel,
                Err(_) => return false,
            },
        };
        let mut state = crate::menu::menu_scroll_state(&rows, panel, self.menus.scroll);
        if !self.menus.flick.advance_scroll_state(&mut state, now) {
            return false;
        }
        self.menus.scroll = state.offset;
        self.menus.scrollbar.note_activity(now);
        if let Some((x, y)) = self.menus.pointer {
            self.update_menu_scrollbar_pointer(&rows, panel, x, y, true, now);
            self.update_menu_hover(&rows, panel, x, y, true, now);
        }
        self.scene_dirty = true;
        true
    }

    /// Resolve the hovered row and eye hover for a menu point.
    fn update_menu_hover(
        &mut self,
        rows: &[crate::menu::Row],
        panel: tinshell_draw::Rect,
        x: f64,
        y: f64,
        pointer: bool,
        _now: f64,
    ) -> Option<usize> {
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
        let row_width = self.menu_row_width(rows.len(), panel);
        let viewport_left = panel.x + crate::menu::MENU_PAD;
        let inside_x = x >= viewport_left && x <= viewport_left + row_width;
        let inside_y = y >= clip_top && y <= clip_top + inner_h;
        let scroll = self.menus.scroll;
        let row_at = if inside_x && inside_y {
            let offset = y - clip_top + scroll;
            (offset >= 0.0)
                .then(|| (offset / crate::menu::ROW_HEIGHT).floor() as usize)
                .filter(|index| *index < rows.len())
        } else {
            None
        };
        let eye_at = if pointer {
            row_at.and_then(|index| {
                let row = rows.get(index)?;
                if !matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }) {
                    return None;
                }
                let row_rect = tinshell_draw::Rect::new(
                    viewport_left,
                    clip_top + index as f64 * crate::menu::ROW_HEIGHT - scroll,
                    row_width,
                    crate::menu::ROW_HEIGHT,
                );
                let eye = crate::menu::password_eye_rect(row_rect, &self.typed_config);
                (x >= eye.x && x <= eye.right() && y >= eye.y && y <= eye.bottom()).then_some(index)
            })
        } else {
            None
        };
        self.menus.hovered_row = row_at;
        self.menus.hovered_eye_row = eye_at;
        row_at
    }

    fn menu_row_rect(
        &self,
        rows_len: usize,
        panel: tinshell_draw::Rect,
        index: usize,
    ) -> tinshell_draw::Rect {
        let row_width = self.menu_row_width(rows_len, panel);
        tinshell_draw::Rect::new(
            panel.x + crate::menu::MENU_PAD,
            panel.y + crate::menu::MENU_PAD + index as f64 * crate::menu::ROW_HEIGHT
                - self.menus.scroll,
            row_width,
            crate::menu::ROW_HEIGHT,
        )
    }

    fn press_menu_text_row(
        &mut self,
        index: usize,
        rows: &[crate::menu::Row],
        bindings: &[crate::menu::MenuBinding],
        panel: tinshell_draw::Rect,
        x: f64,
        y: f64,
    ) -> bool {
        let Some(row) = rows.get(index) else {
            return false;
        };
        let row_rect = self.menu_row_rect(rows.len(), panel, index);
        match &row.kind {
            crate::menu::RowKind::Entry {
                label,
                value,
                cursor,
                ..
            } => {
                let Some(crate::menu::MenuAction::SgEdit { field }) = bindings
                    .get(index)
                    .and_then(|binding| binding.body.clone().or_else(|| binding.trailing.clone()))
                else {
                    return false;
                };
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let click_index = crate::menu::inline_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    label,
                    value,
                    *cursor,
                    x,
                );
                let already_editing = self
                    .menus
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.field == field);
                if !already_editing {
                    self.apply_menu_action(
                        crate::menu::MenuAction::SgEdit { field },
                        self.host_now_ms,
                    );
                }
                if let Some(edit) = self.menus.edit.as_mut()
                    && edit.field == field
                {
                    let index = click_index.min(edit.buffer.char_count());
                    edit.buffer.set_cursor(index);
                    edit.buffer.move_cursor_to(index, true);
                }
                self.menus.text_drag = Some(crate::menu::MenuTextDrag {
                    target: crate::menu::MenuTextTarget::Entry(field),
                    row: index,
                });
                true
            }
            crate::menu::RowKind::PasswordEntry {
                value,
                visible,
                cursor,
                ..
            } => {
                let eye = crate::menu::password_eye_rect(row_rect, &self.typed_config);
                if x >= eye.x && x <= eye.right() && y >= eye.y && y <= eye.bottom() {
                    return false;
                }
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let click_index = crate::menu::password_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    value,
                    *visible,
                    *cursor,
                    x,
                );
                let cursor_index = click_index.min(self.models.wifi.password_buffer.char_count());
                self.models.wifi.password_buffer.set_cursor(cursor_index);
                self.models
                    .wifi
                    .password_buffer
                    .move_cursor_to(cursor_index, true);
                self.menus.text_drag = Some(crate::menu::MenuTextDrag {
                    target: crate::menu::MenuTextTarget::Password,
                    row: index,
                });
                true
            }
            _ => false,
        }
    }

    fn drag_menu_text_row(
        &mut self,
        drag: crate::menu::MenuTextDrag,
        rows: &[crate::menu::Row],
        panel: tinshell_draw::Rect,
        x: f64,
    ) -> bool {
        let Some(row) = rows.get(drag.row) else {
            self.menus.text_drag = None;
            return false;
        };
        let row_rect = self.menu_row_rect(rows.len(), panel, drag.row);
        match (drag.target, &row.kind) {
            (
                crate::menu::MenuTextTarget::Entry(field),
                crate::menu::RowKind::Entry {
                    label,
                    value,
                    cursor,
                    ..
                },
            ) => {
                if !self
                    .menus
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.field == field)
                {
                    self.menus.text_drag = None;
                    return false;
                }
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let index = crate::menu::inline_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    label,
                    value,
                    *cursor,
                    x,
                );
                let Some(edit) = self.menus.edit.as_mut() else {
                    return false;
                };
                edit.buffer.move_cursor_to(index, true)
            }
            (
                crate::menu::MenuTextTarget::Password,
                crate::menu::RowKind::PasswordEntry {
                    value,
                    visible,
                    cursor,
                    ..
                },
            ) => {
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let index = crate::menu::password_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    value,
                    *visible,
                    *cursor,
                    x,
                );
                self.models.wifi.password_buffer.move_cursor_to(index, true)
            }
            _ => {
                self.menus.text_drag = None;
                false
            }
        }
    }

    fn handle_menu_pointer(
        &mut self,
        kind: &PointerKind,
        x: f64,
        y: f64,
        source: InputSource,
        now: f64,
    ) {
        let Some(open) = self.menus.open else {
            return;
        };
        if open == crate::app::MenuKind::ScreengrabCapture {
            let overlay = self.capture_overlay_geometry();
            if matches!(kind, PointerKind::Press(PRIMARY_POINTER_BUTTON))
                && let Some(index) =
                    crate::menu::capture_overlay_button_at_in(x, y, overlay.width, overlay.height)
            {
                let choices = ["fullscreen", "window", "select", "cancel"];
                let mode = choices[index].to_string();
                self.apply_menu_action(crate::menu::MenuAction::Capture { mode }, self.host_now_ms);
            }
            return;
        }
        let Some(model) = self.live_menu_model() else {
            return;
        };
        let rows = model.rows.clone();
        let bindings = model.bindings.clone();
        let panel = crate::menu::shell_menu_panel(&self.typed_config, &rows)
            .unwrap_or(tinshell_draw::Rect::new(0.0, 0.0, 320.0, 296.0));
        let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
        let pointer = matches!(source, InputSource::Pointer);
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                if pointer {
                    self.menus.pointer = Some((x, y));
                }
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
                if let Some(drag) = self.menus.text_drag {
                    self.drag_menu_text_row(drag, &rows, panel, x);
                }
                self.refresh_live_samples();
            }
            PointerKind::Leave => {
                self.menus.flick.cancel();
                self.menus.pointer = None;
                self.menus.hovered_row = None;
                self.menus.hovered_eye_row = None;
                self.menus.text_drag = None;
                self.menus.scrollbar.set_pointer(false, false, now);
                self.refresh_live_samples();
            }
            PointerKind::Axis { dy, .. } => {
                self.menus.flick.cancel();
                let content = rows.len() as f64 * crate::menu::ROW_HEIGHT;
                let max_scroll = (content - inner_h).max(0.0);
                self.menus.scroll = (self.menus.scroll + dy).clamp(0.0, max_scroll);
                if *dy != 0.0 {
                    self.menus.scrollbar.note_activity(now);
                }
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
                self.refresh_live_samples();
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = map_axis_source(*source);
                self.menus
                    .flick
                    .input(*dx, *dy, source, *stop, *timestamp_ms);
                if pointer {
                    self.menus.pointer = Some((x, y));
                }
                if *dy != 0.0 {
                    let content = rows.len() as f64 * crate::menu::ROW_HEIGHT;
                    let max_scroll = (content - inner_h).max(0.0);
                    self.menus.scroll = (self.menus.scroll + *dy).clamp(0.0, max_scroll);
                    self.menus.scrollbar.note_activity(now);
                }
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
                self.refresh_live_samples();
            }
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                self.menus.flick.cancel();
                self.menus.pointer = Some((x, y));
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                let row_at = self.update_menu_hover(&rows, panel, x, y, pointer, now);
                let mut handled = false;
                if let Some(index) = row_at {
                    handled = self.press_menu_text_row(index, &rows, &bindings, panel, x, y);
                    if !handled && let Some(binding) = bindings.get(index).cloned() {
                        let row_width = self.menu_row_width(rows.len(), panel);
                        let row_right = panel.x + crate::menu::MENU_PAD + row_width;
                        let trailing_zone =
                            row_right - crate::menu::ROW_R - crate::menu::ACTION_BOX;
                        let action = if x >= trailing_zone {
                            binding.trailing.or(binding.body)
                        } else {
                            binding.body.clone()
                        };
                        if let Some(action) = action {
                            self.apply_menu_action(action, self.host_now_ms);
                            handled = true;
                        }
                    }
                }
                if handled && self.menus.open.is_some() {
                    self.sync_menu_panel();
                    if let Some(model) = self.live_menu_model() {
                        let rows = model.rows;
                        let panel = crate::menu::shell_menu_panel(&self.typed_config, &rows)
                            .unwrap_or(panel);
                        self.update_menu_hover(&rows, panel, x, y, pointer, now);
                    }
                    self.refresh_live_samples();
                }
            }
            PointerKind::Release(button)
                if *button == PRIMARY_POINTER_BUTTON && self.menus.text_drag.is_some() =>
            {
                self.menus.text_drag = None;
                self.refresh_live_samples();
            }
            _ => {}
        }
    }

    fn sync_menu_panel(&mut self) {
        let Some(model) = self.live_menu_model() else {
            return;
        };
        let panel = if model.rows.is_empty() {
            None
        } else {
            crate::menu::shell_menu_panel(&self.typed_config, &model.rows).ok()
        };
        if self.menus.panel_rect != panel {
            let overflowing =
                panel.is_some_and(|rect| crate::menu::menu_scrollbar_overflows(&model.rows, rect));
            self.menus.panel_rect = panel;
            if !overflowing {
                self.menus.scrollbar = tinshell_ui::scroll::Scrollbar::new(
                    tinshell_ui::scroll::ScrollbarSpec::dock_menu(),
                );
            }
            self.scene_dirty = true;
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        }
        if let Some(hovered) = self.menus.hovered_row
            && hovered >= model.rows.len()
        {
            self.menus.hovered_row = None;
        }
        if let Some(eye) = self.menus.hovered_eye_row {
            let password_row = model
                .rows
                .get(eye)
                .is_some_and(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }));
            if !password_row {
                self.menus.hovered_eye_row = None;
            }
        }
    }

    fn handle_move_pointer(&mut self, kind: &PointerKind, x: f64, y: f64, now: f64) -> bool {
        if !self.row.is_move_mode() {
            return false;
        }
        match kind {
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                if self
                    .router
                    .hit(&self.row, &self.typed_config, x, y)
                    .as_deref()
                    != Some("overflow")
                {
                    return true;
                }
                self.router.clear_touch_press();
                if self.move_double_press(now) {
                    self.commit_move_cancel(now, InputSource::Pointer, Some((x, y)));
                    return true;
                }
                self.move_last_press_ms = Some(now);
                self.move_pointer_down = true;
                self.move_drag_origin = Some((x, y));
                self.row.begin_move_drag(false, now);
                true
            }
            PointerKind::Motion => {
                if self.move_pointer_down {
                    let origin = self.move_drag_origin.unwrap_or((x, y));
                    self.row.update_move_drag(x - origin.0, y - origin.1);
                    if self.row.is_moving_drag() {
                        // A real drag is not a double click, matching the v1
                        // gesture click that resets its press counter on motion.
                        self.move_last_press_ms = None;
                        self.router.forget_pointer();
                    }
                    self.refresh_live_samples();
                }
                true
            }
            PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                if self.move_pointer_down {
                    self.move_pointer_down = false;
                    self.move_drag_origin = None;
                    if self.row.end_move_drag(now)
                        && let Some(position) = self.row.move_snap_pos().map(ToString::to_string)
                    {
                        self.state.set_position(&position);
                    }
                    self.refresh_live_samples();
                }
                true
            }
            _ => true,
        }
    }

    fn handle_move_touch(&mut self, phase: &TouchPhase, x: f64, y: f64, now: f64) -> bool {
        if !self.row.is_move_mode() {
            return false;
        }
        match phase {
            TouchPhase::Down => {
                if self
                    .router
                    .hit(&self.row, &self.typed_config, x, y)
                    .as_deref()
                    != Some("overflow")
                {
                    return true;
                }
                self.router.note_touch_press(now);
                if self.move_double_press(now) {
                    self.commit_move_cancel(now, InputSource::Touch, None);
                    return true;
                }
                self.move_last_press_ms = Some(now);
                self.move_pointer_down = true;
                self.move_drag_origin = Some((x, y));
                self.row.begin_move_drag(true, now);
                true
            }
            TouchPhase::Motion => {
                if self.move_pointer_down {
                    let origin = self.move_drag_origin.unwrap_or((x, y));
                    self.row.update_move_drag(x - origin.0, y - origin.1);
                    if self.row.is_moving_drag() {
                        self.move_last_press_ms = None;
                    }
                    self.refresh_live_samples();
                }
                true
            }
            TouchPhase::Up | TouchPhase::Cancel => {
                if self.move_pointer_down {
                    self.move_pointer_down = false;
                    self.move_drag_origin = None;
                    if self.row.end_move_drag(now)
                        && let Some(position) = self.row.move_snap_pos().map(ToString::to_string)
                    {
                        self.state.set_position(&position);
                    }
                    self.refresh_live_samples();
                }
                true
            }
        }
    }

    fn move_double_press(&self, now: f64) -> bool {
        self.move_last_press_ms
            .is_some_and(|last| now - last >= 0.0 && now - last <= MOVE_DOUBLE_PRESS_MS)
    }

    fn commit_move_cancel(&mut self, now: f64, source: InputSource, pointer: Option<(f64, f64)>) {
        self.move_last_press_ms = None;
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        if let Some(position) = self.row.move_snap_pos().map(ToString::to_string) {
            self.state.set_position(&position);
        }
        self.move_cancel_rearm = true;
        let cause = match source {
            InputSource::Pointer => {
                let (x, y) = pointer.unwrap_or((0.0, 0.0));
                MoveExitCause::Pointer { x, y }
            }
            InputSource::Touch => MoveExitCause::Touch,
        };
        let action = self.row.commit_move();
        self.apply_row_action_with_exit(action, now, cause);
        self.update_clock_readouts(now.max(0.0) as u64);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }

    fn clear_row_cursor_state(&mut self, now: f64) {
        let names: Vec<String> = self.row.cursor_inside().iter().cloned().collect();
        for name in names {
            self.row.cursor_leave(&name, now);
        }
    }

    fn prepare_pointer_after_move(&mut self, x: f64, y: f64, now: f64) {
        self.clear_hover_state(now);
        self.router.clear_touch_press();
        self.router.last_leave = None;
        self.router.last_pointer = Some((x, y));
        self.router.last_in_bounds_motion_ms = now;
        self.router.now_ms = now;
    }

    fn clear_move_mode_state(&mut self, now_ms: u64) {
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        self.move_last_press_ms = None;
        self.move_cancel_rearm = false;
        if self.row.is_move_mode() {
            self.row.exit_move_mode();
        }
        let now = now_ms as f64;
        let config = self.typed_config.clone();
        if self.live.panel_open("overflow") || self.live.is_closing("overflow") {
            self.live.clear_panel("overflow", now, &config);
        }
        if self.panel_hub.current() == Some("overflow") {
            self.panel_hub.close_open_panel();
        }
        self.panel_auto_close
            .set_panel_state(false, PanelOrigin::Pointer, now);
        self.row.set_overflow_panel_open(false, now);
        self.row.set_panel_open("overflow", false);
        self.row.detach_panel("overflow");
        self.row.end_reveal(now);
        self.clock.panel_toggled = false;
        self.clock.cursor_in_overflow = false;
        let mode_step = match self.row.mode() {
            crate::state::OverflowMode::Hide => 0,
            crate::state::OverflowMode::Show => 1,
            crate::state::OverflowMode::Auto => 2,
        };
        self.models.overflow.set_direct(mode_step);
        self.router.clear_touch_press();
        self.router.set_band_frozen(false);
    }

    /// Resume the overflow clock after move exit according to how it ended.
    fn rearm_clock_after_move(&mut self, now_ms: f64, cause: MoveExitCause) {
        let now_u = now_ms.max(0.0) as u64;
        let now = now_ms.max(0.0);
        if !self.typed_config.appearance.clock.enabled {
            self.clock_deadline_ms = None;
            return;
        }
        let interval = self.typed_config.timing.clock_tick_ms.max(1.0) as u64;
        self.clock_deadline_ms = Some(now_u.saturating_add(interval));
        let config = self.typed_config.clone();
        let active = self.clock_is_active();
        let mut state = match cause {
            MoveExitCause::Timeout | MoveExitCause::Explicit => {
                self.clock_timeline.show_now(wall_dial_time())
            }
            MoveExitCause::Touch => self.clock_timeline.fade_in_now(now, &config),
            MoveExitCause::Pointer { .. } => {
                if active {
                    self.clock_timeline.advance(now, true, &config)
                } else {
                    self.clock_timeline.fade_in_now(now, &config)
                }
            }
        };
        state.panel_toggled = self.clock.panel_toggled;
        state.cursor_in_overflow = self.clock.cursor_in_overflow;
        state.notch = self.clock.notch.take();
        state.notch_layers = self.clock.notch_layers.take();
        state.text_layers = self.clock.text_layers.take();
        state.recording_pulse = self.clock.recording_pulse;
        self.clock = state;
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
    }

    /// Handle pointer events that belong to the open applet panel.
    fn handle_panel_pointer(
        &mut self,
        kind: &PointerKind,
        x: f64,
        y: f64,
        source: InputSource,
        now: f64,
    ) -> bool {
        match kind {
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                if let Some(name) = self.panel_open_at(x, y) {
                    self.begin_panel_drag(&name, x, y, source, now);
                    return true;
                }
                false
            }
            PointerKind::Motion => {
                if self.models.pointer_drag.is_some() {
                    self.update_panel_drag(x, y, now);
                    return true;
                }
                false
            }
            PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                if self.models.pointer_drag.is_some() {
                    self.finish_panel_drag(x, y, now);
                    return true;
                }
                false
            }
            PointerKind::Leave => self.models.pointer_drag.is_some(),
            _ => false,
        }
    }

    fn handle_panel_touch(&mut self, phase: &TouchPhase, x: f64, y: f64, now: f64) -> bool {
        match phase {
            TouchPhase::Down => {
                if let Some(name) = self.panel_open_at(x, y) {
                    self.panel_hub.set_origin(PanelOrigin::Touch);
                    self.panel_auto_close
                        .set_panel_state(true, PanelOrigin::Touch, now);
                    self.begin_panel_drag(&name, x, y, InputSource::Touch, now);
                    return true;
                }
                false
            }
            TouchPhase::Motion => {
                if self.models.pointer_drag.is_some() {
                    self.update_panel_drag(x, y, now);
                    return true;
                }
                false
            }
            TouchPhase::Up => {
                if self.models.pointer_drag.is_some() {
                    self.finish_panel_drag(x, y, now);
                    self.panel_auto_close.note_touch_interaction(now);
                    return true;
                }
                false
            }
            TouchPhase::Cancel => {
                if self.models.pointer_drag.is_some() {
                    self.cancel_panel_drag();
                    return true;
                }
                false
            }
        }
    }

    fn begin_panel_drag(&mut self, name: &str, x: f64, y: f64, source: InputSource, _now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let from_touch = source == InputSource::Touch;
        let origin = self.panel_hub.origin().unwrap_or(PanelOrigin::Pointer);
        let start_muted = if name == "volume" {
            self.live
                .applet("volume")
                .is_some_and(|applet| applet.muted)
        } else {
            false
        };
        let (anchor_value, anchor_centre, start_display) = match name {
            "volume" | "brightness" => {
                let applet = self.live.applet(name);
                let target = applet.map(|applet| applet.target).unwrap_or(0.0);
                let display = applet.map(|applet| applet.display).unwrap_or(0.0);
                (
                    target,
                    crate::panels::value_to_icon_centre_y(&config, &geometry, target, 0.0, 100.0),
                    display,
                )
            }
            "battery" => {
                let slider = &self.models.battery.slider;
                (
                    slider.target,
                    crate::panels::value_to_icon_centre_y(
                        &config,
                        &geometry,
                        slider.target,
                        0.0,
                        100.0,
                    ),
                    slider.display,
                )
            }
            "workspaces" => {
                let slider = &self.models.workspaces.slider;
                (
                    slider.target,
                    crate::panels::value_to_icon_centre_y(
                        &config,
                        &geometry,
                        slider.target,
                        0.0,
                        100.0,
                    ),
                    slider.display,
                )
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let display = self
                    .models
                    .step_live(other)
                    .map(|step| step.display)
                    .unwrap_or(0.0);
                (
                    display,
                    crate::applet_live::step_coord_for_value(&config, &geometry, display, count),
                    display,
                )
            }
        };
        if matches!(name, "volume" | "brightness")
            && let Some(applet) = self.live.applet_mut(name)
        {
            applet.begin_drag();
        }
        self.models.pointer_drag = Some(crate::applet_live::PanelPointer {
            name: name.to_string(),
            press_coord: coord,
            anchor_value,
            anchor_centre,
            start_display,
            start_muted,
            dragging: false,
            from_touch,
            origin,
        });
    }

    fn update_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let Some(drag) = self.models.pointer_drag.clone() else {
            return;
        };
        let off = coord - drag.press_coord;
        if !drag.dragging && off.abs() <= config.appearance.thresholds.drag_dead_zone.max(0.0) {
            return;
        }
        if let Some(pointer) = self.models.pointer_drag.as_mut() {
            pointer.dragging = true;
        }
        match drag.name.as_str() {
            "volume" | "brightness" => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw =
                    (drag.anchor_value + geometry.grow_dir as f64 * off / range).clamp(0.0, 100.0);
                let target = raw.round().clamp(0.0, 100.0);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.display = raw;
                    applet.target = target;
                }
                self.apply_live_commit_state(&drag.name, target);
                self.live_commits
                    .schedule(&drag.name, target, now.max(0.0) as u64);
            }
            "battery" => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
                self.models.battery.slider.drag_to(raw);
            }
            "workspaces" => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
                self.models.workspaces.slider.drag_to(raw);
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let display = crate::applet_live::step_value_from_coord(
                    &config,
                    &geometry,
                    drag.anchor_centre + off,
                    count,
                );
                if let Some(step) = self.models.step_live_mut(other) {
                    step.drag_to(display.clamp(0.0, (count - 1) as f64));
                }
            }
        }
        self.refresh_live_samples();
    }

    fn finish_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        match drag.name.as_str() {
            "volume" | "brightness" => {
                let value = if drag.dragging {
                    self.live
                        .applet(&drag.name)
                        .map(|applet| applet.target)
                        .unwrap_or(drag.start_display)
                } else {
                    crate::panels::icon_centre_y_to_value(&config, &geometry, coord, 0.0, 100.0)
                        .round()
                        .clamp(0.0, 100.0)
                };
                let opening = self.live.panel_opening(&drag.name);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.end_drag();
                    if drag.dragging {
                        applet.target = value;
                        applet.start_settle(now, &config, opening);
                    } else {
                        applet.display = value;
                        applet.target = value;
                        applet.start_settle(now, &config, false);
                    }
                }
                if let Some(commit_value) =
                    self.live_commits
                        .take_final(&drag.name, value, now.max(0.0) as u64)
                {
                    self.commit_live_continuous(&drag.name, commit_value);
                }
            }
            "battery" => {
                let opening = self.live.panel_opening("battery");
                let slider = &mut self.models.battery.slider;
                if drag.dragging {
                    slider.start_settle(now, &config, opening);
                } else {
                    let value = crate::panels::icon_centre_y_to_value(
                        &config, &geometry, coord, 0.0, 100.0,
                    );
                    slider.click_value(value);
                }
                let value = slider.target;
                self.commit_continuous_value("battery", value, now);
            }
            "workspaces" => {
                let opening = self.live.panel_opening("workspaces");
                let slider = &mut self.models.workspaces.slider;
                if drag.dragging {
                    slider.start_settle(now, &config, opening);
                } else {
                    let value = crate::panels::icon_centre_y_to_value(
                        &config, &geometry, coord, 0.0, 100.0,
                    );
                    slider.click_value(value);
                }
                let value = slider.target;
                self.commit_continuous_value("workspaces", value, now);
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let target = if drag.dragging {
                    self.models
                        .step_live(other)
                        .map(|step| step.display)
                        .unwrap_or(0.0)
                } else {
                    crate::applet_live::step_value_from_coord(&config, &geometry, coord, count)
                }
                .round()
                .clamp(0.0, (count - 1) as f64) as usize;
                let pins_menu = matches!(other, "wifi" | "bluetooth" | "screengrab")
                    && self.step_selection_pins_menu(other, target);
                if let Some(step) = self.models.step_live_mut(other) {
                    step.start_snap(target, now, config.timing.step_snap.max(0.0));
                }
                if matches!(other, "wifi" | "bluetooth" | "screengrab") {
                    if pins_menu {
                        self.menus.option_pin = Some(other.to_string());
                        self.live.cancel_leave(other);
                    } else if self.menus.option_pin.as_deref() == Some(other) {
                        self.menus.option_pin = None;
                    }
                }
            }
        }
        if drag.from_touch || drag.origin == PanelOrigin::Touch {
            self.panel_auto_close.note_touch_interaction(now);
        }
        self.refresh_live_samples();
    }

    fn cancel_panel_drag(&mut self) {
        // Restore the value the drag started from.
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        match drag.name.as_str() {
            "volume" | "brightness" => {
                self.live_commits.cancel(&drag.name);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.end_drag();
                    applet.display = drag.start_display;
                    applet.target = drag.anchor_value;
                    applet.reading = drag.anchor_value;
                    if drag.name == "volume" {
                        applet.muted = drag.start_muted;
                    }
                }
            }
            "battery" => {
                let slider = &mut self.models.battery.slider;
                slider.display = drag.start_display;
                slider.target = (drag.start_display / slider.step).round() * slider.step;
            }
            "workspaces" => {
                let slider = &mut self.models.workspaces.slider;
                slider.display = drag.start_display;
                slider.target = (drag.start_display / slider.step).round() * slider.step;
            }
            other => {
                if let Some(step) = self.models.step_live_mut(other) {
                    step.drag_to(drag.start_display);
                }
            }
        }
    }

    fn apply_live_commit_state(&mut self, key: &str, value: f64) {
        let value = value.clamp(0.0, 100.0);
        if !value.is_finite() {
            return;
        }
        match key {
            "volume" => {
                if let Some(applet) = self.live.applet_mut("volume") {
                    applet.reading = value;
                    if value > 0.0 {
                        applet.muted = false;
                    }
                }
            }
            "brightness" => {
                if let Some(applet) = self.live.applet_mut("brightness") {
                    applet.reading = value;
                }
            }
            _ => {}
        }
    }

    fn commit_live_continuous(&mut self, key: &str, value: f64) {
        let value = value.clamp(0.0, 100.0);
        if !value.is_finite() {
            return;
        }
        self.apply_live_commit_state(key, value);
        match key {
            "volume" => {
                let _ = self
                    .backend
                    .call("volume", "setVolume", &[Value::from(value)]);
            }
            "brightness" => {
                let _ =
                    self.backend
                        .call("brightness", "setScreenBrightness", &[Value::from(value)]);
            }
            _ => {}
        }
    }

    fn flush_due_live_commits(&mut self, now_ms: u64) -> bool {
        let due = self.live_commits.take_due(now_ms);
        let changed = !due.is_empty();
        for (key, value) in due {
            self.commit_live_continuous(&key, value);
        }
        changed
    }

    fn commit_continuous_value(&mut self, key: &str, value: f64, now_ms: f64) {
        let config = self.typed_config.clone();
        match key {
            "battery" => {
                let cap = (value.round() as i64).clamp(0, 100);
                let _ = self.backend.call(
                    "fs",
                    "writeFileAsync",
                    &[
                        Value::String(
                            "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
                        ),
                        Value::String(cap.to_string()),
                    ],
                );
                let _ = self.backend.call(
                    "battery",
                    "chargeThresholdStore.set",
                    &[
                        Value::String("chargeThreshold".to_string()),
                        Value::from(cap),
                    ],
                );
                // The store and sysfs writes land asynchronously; a synchronous
                // read here returns the old cap and pulls the released slider back.
                self.models.battery.cap = Some(cap as f64);
                self.models.battery.cap_verified = true;
                self.models.battery.slider.reading = cap as f64;
                self.models.battery.slider.target = cap as f64;
            }
            "workspaces" => {
                let ws = (1.0 + (value / 10.0).round()).clamp(1.0, 11.0) as i64;
                let _ = self
                    .backend
                    .call("workspaces", "jumpToWorkspace", &[Value::from(ws)]);
                self.models.workspaces.active = ws;
                self.models.workspaces.slider.apply(
                    ((ws - 1) * 10) as f64,
                    now_ms,
                    &config,
                    false,
                    false,
                );
            }
            _ => {}
        }
    }

    /// Earliest timer deadline cached at the end of the last tick.
    pub fn cached_deadline_ms(&self) -> Option<u64> {
        self.deadline_cache
    }

    /// Earliest timer deadline for the shared loop wait.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.compute_deadline_ms()
    }

    fn compute_deadline_ms(&self) -> Option<u64> {
        let now = self.host_now_ms as f64;
        let mut earliest: Option<u64> = None;
        let mut push = |deadline: u64| {
            earliest = Some(earliest.map_or(deadline, |current| current.min(deadline)));
        };
        if let Some(deadline) = self.clock_deadline_ms {
            push(deadline);
        }
        if self.typed_config.appearance.clock.enabled {
            if let Some(deadline) = self.clock_timeline.next_deadline_ms() {
                push(deadline);
            }
            if let Some(deadline) = self
                .clock_timeline
                .next_frame_ms(now, self.typed_config.timing.framerate)
            {
                push(deadline.ceil().max(0.0) as u64);
            }
            for deadline in [
                self.clock_notch_fade
                    .next_frame_ms(now, self.typed_config.timing.framerate),
                self.clock_text_fade
                    .next_frame_ms(now, self.typed_config.timing.framerate),
            ]
            .into_iter()
            .flatten()
            {
                push(deadline.ceil().max(0.0) as u64);
            }
        }
        if !self.touch_hold_active()
            && let Some(deadline) = self.panel_auto_close.deadline_ms()
        {
            push(deadline.ceil().max(0.0) as u64);
        }
        if let Some(deadline) = self
            .fade
            .next_frame_ms(now, self.typed_config.timing.framerate)
        {
            push(deadline.ceil().max(0.0) as u64);
        }
        if let Some(deadline) = self
            .menus
            .next_frame_ms(now, self.typed_config.timing.framerate)
        {
            push(deadline.ceil().max(0.0) as u64);
        }
        for deadline in [
            self.router.next_deadline_ms(),
            self.row.next_deadline_ms(now),
            self.live.next_deadline_ms(now, &self.typed_config),
            self.models
                .next_deadline_ms(self.host_now_ms as f64, &self.typed_config),
        ]
        .into_iter()
        .flatten()
        {
            if deadline.is_finite() {
                push(deadline.ceil().max(0.0) as u64);
            }
        }
        if let Some(transient) = &self.clock_lanes.transient {
            push(transient.until_ms.ceil().max(0.0) as u64);
        }
        if self.clock_smooth_active(self.host_now_ms) {
            let interval = crate::live::frame_interval_ms(self.typed_config.timing.framerate)
                .unwrap_or(1_000.0);
            push(
                self.host_now_ms
                    .saturating_add(interval.ceil().max(1.0) as u64),
            );
        }
        if let Some(deadline) = self.backend_poll_deadlines.values().copied().min() {
            push(deadline);
        }
        if let Some(deadline) = self.live_commits.next_deadline_ms() {
            push(deadline);
        }
        if let Some(pending) = &self.pending_capture {
            push(pending.due_ms);
        }
        if let Some(deadline) = self
            .menu_spinner
            .next_deadline_ms(now, self.typed_config.timing.framerate)
        {
            push(deadline.ceil().max(0.0) as u64);
        }
        if self.menu_scrollbar_enabled()
            && let Some(deadline) = self
                .menus
                .scrollbar
                .next_deadline_ms(now, self.typed_config.timing.framerate)
        {
            push(deadline.ceil().max(0.0) as u64);
        }
        if self.menu_scrollbar_enabled()
            && let Some(deadline) = self
                .menus
                .flick
                .next_deadline_ms(now, self.typed_config.timing.framerate)
        {
            push(deadline.ceil().max(0.0) as u64);
        }
        earliest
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

    /// Host loop tick: skip full timer work when no deadline is due and no
    /// state or backend wake needs draining.
    pub fn host_tick(&mut self, now_ms: u64) {
        if self
            .deadline_cache
            .is_some_and(|deadline| now_ms < deadline)
            && !self.scene_dirty
            && !self.backend.wake_pending()
        {
            self.host_now_ms = now_ms;
            self.host_anchor = std::time::Instant::now();
            self.host_anchor_ms = now_ms;
            return;
        }
        self.full_tick_count = self.full_tick_count.wrapping_add(1);
        self.tick(now_ms);
    }

    /// Advance all dock timers for `now_ms`, optionally stamping `wall`.
    pub fn tick_with_clock(&mut self, now_ms: u64, wall: Option<DialTime>) {
        let had_due_deadline = self
            .deadline_cache
            .is_some_and(|deadline| now_ms >= deadline);
        let clock_before = self.clock_hash();
        let now = now_ms as f64;
        self.host_now_ms = now_ms;
        self.host_anchor = std::time::Instant::now();
        self.host_anchor_ms = now_ms;
        let capture_changed = self.tick_pending_capture(now_ms);
        let live_commits_changed = self.flush_due_live_commits(now_ms);
        if self.typed_config.appearance.clock.enabled {
            let reappeared = self.clock_timeline.reappear_pending()
                && self
                    .clock_timeline
                    .reappear_at_ms()
                    .is_some_and(|at| now >= at);
            let due_clock = self
                .clock_deadline_ms
                .is_some_and(|deadline| now_ms >= deadline);
            if due_clock {
                self.clock_timeline
                    .stamp(wall.unwrap_or_else(wall_dial_time));
                let interval = self.typed_config.timing.clock_tick_ms.max(1.0) as u64;
                self.clock_deadline_ms = Some(now_ms.saturating_add(interval));
            } else if reappeared {
                self.clock_timeline
                    .stamp(wall.unwrap_or_else(wall_dial_time));
            }
            let active = self.clock_is_active();
            let mut state = self.clock_timeline.advance(now, active, &self.typed_config);
            state.panel_toggled = self.clock.panel_toggled;
            state.cursor_in_overflow = self.clock.cursor_in_overflow;
            state.notch = self.clock.notch.take();
            state.notch_layers = self.clock.notch_layers.take();
            state.text_layers = self.clock.text_layers.take();
            state.recording_pulse = self.clock.recording_pulse;
            self.clock = state;
        } else {
            self.clock_deadline_ms = None;
        }
        let routed = self.router.tick(&self.row, &self.typed_config, now);
        self.apply_route_events(routed, now);
        let recording_before = self.models.screengrab.recording;
        let backend_changed = self.poll_backend(now_ms);
        let menu_changed = self.poll_open_menu(now_ms);
        let menu_flick_changed = self.advance_menu_flick(now);
        let menu_scrollbar_changed = self.tick_menu_scrollbar(now);
        if let Some(name) = self.panel_hub.current().map(str::to_string)
            && self.panel_pinned_by_menu(&name)
        {
            self.live.cancel_leave(&name);
        }
        let live_tick = {
            let config = &self.typed_config;
            self.live.tick(now, config)
        };
        let live_closed = !live_tick.close_finished.is_empty();
        for name in live_tick.close_finished {
            if name == "overflow" {
                let config = self.typed_config.clone();
                self.live.clear_panel("overflow", now, &config);
                self.finalize_overflow_close(now);
            } else if self.panel_hub.current() == Some(name.as_str()) {
                self.close_open_panel(now);
            } else {
                self.finish_retired_panel(&name, now);
            }
        }
        self.sync_panel_growths();
        if !self.live.panel_opening("battery") {
            self.models
                .battery
                .slider
                .release_settle_hold(now, &self.typed_config);
        }
        if !self.live.panel_opening("workspaces") {
            self.models
                .workspaces
                .slider
                .release_settle_hold(now, &self.typed_config);
        }
        self.models.performance.visible = self
            .row
            .entry("performance")
            .is_none_or(|entry| !entry.hidden);
        self.models.battery.visible = self.row.entry("battery").is_none_or(|entry| !entry.hidden);
        let media_visible = self
            .row
            .entry("media")
            .is_some_and(|entry| !entry.hidden && (!entry.suppressed || entry.appear > 0.001));
        self.models.media.visible = media_visible;
        self.models.media.panel_open = self.live.panel_open("media");
        self.models.open_panel = self.live.active_panel_name();
        let actions = self
            .models
            .tick(&mut self.backend, &self.typed_config, now_ms);
        let actions_changed = !actions.is_empty();
        for action in actions {
            let StepAction::Select { key, step } = action;
            self.run_step_action(&key, step, now_ms);
        }
        self.update_menu_spinner(now_ms);
        if self.models.pointer_drag.is_none() {
            self.sync_screengrab_step(now_ms);
        }
        self.prune_menu_option_pin();
        if recording_before && !self.models.screengrab.recording && self.capture_active {
            self.capture_active = false;
            self.sync_capture_visibility(now);
        }
        if !self.touch_hold_active() && self.panel_auto_close.tick(now) {
            let grace = self.typed_config.timing.leave_grace.max(0.0);
            if self.panel_hub.is_open() {
                let pinned = self
                    .panel_hub
                    .current()
                    .is_some_and(|name| self.panel_pinned_by_menu(name));
                if !pinned {
                    if grace <= 0.0 {
                        self.begin_close_open_panel(now);
                    } else {
                        self.live.schedule_auto_close_leave(now, grace);
                    }
                }
            } else if self.row.is_overflow_panel_open() {
                if grace <= 0.0 {
                    self.close_overflow_panel(now);
                } else {
                    self.live.schedule_auto_close_leave(now, grace);
                }
            }
        }
        let action = self.row.tick(now);
        let row_changed = !matches!(action, RowAction::None);
        self.apply_row_action(action, now);
        self.update_clock_readouts(now_ms);
        let settled = self.sync_model_visibility();
        self.apply_route_events(settled, now);
        let menu_fade_changed = self.menus.tick(now);
        let clock_changed = clock_before != self.clock_hash();
        if had_due_deadline
            || self.scene_dirty
            || backend_changed
            || menu_changed
            || menu_flick_changed
            || menu_scrollbar_changed
            || menu_fade_changed
            || capture_changed
            || live_commits_changed
            || actions_changed
            || live_closed
            || row_changed
            || clock_changed
        {
            self.refresh_live_samples();
        }
        self.deadline_cache = self.compute_deadline_ms();
        self.refresh_bindings_revision();
    }

    fn apply_row_action(&mut self, action: RowAction, now_ms: f64) {
        self.apply_row_action_with_exit(action, now_ms, MoveExitCause::Timeout);
    }

    fn pill_layer_origin(&self) -> Option<(f64, f64)> {
        let spec = self.layer_specs().into_iter().next()?;
        let (width, height) = spec.wire_size();
        let width = f64::from(width);
        let height = f64::from(height);
        let x = if spec.anchors.contains(Anchors::LEFT) {
            f64::from(spec.margins.left)
        } else if spec.anchors.contains(Anchors::RIGHT) {
            self.screen_size.0 - f64::from(spec.margins.right) - width
        } else {
            (self.screen_size.0 - width) / 2.0
        };
        let y = if spec.anchors.contains(Anchors::TOP) {
            f64::from(spec.margins.top)
        } else if spec.anchors.contains(Anchors::BOTTOM) {
            self.screen_size.1 - f64::from(spec.margins.bottom) - height
        } else {
            (self.screen_size.1 - height) / 2.0
        };
        Some((x, y))
    }

    /// Move mode collapses the layer to the overflow disc; translate a pointer
    /// coordinate into the restored full-band surface after the origin moves.
    fn moved_pointer(&self, old_origin: Option<(f64, f64)>, x: f64, y: f64) -> (f64, f64) {
        let Some(old) = old_origin else {
            return (x, y);
        };
        let Some(new) = self.pill_layer_origin() else {
            return (x, y);
        };
        (x + old.0 - new.0, y + old.1 - new.1)
    }

    fn apply_row_action_with_exit(&mut self, action: RowAction, now_ms: f64, cause: MoveExitCause) {
        let old_origin = match cause {
            MoveExitCause::Pointer { .. } => self.pill_layer_origin(),
            _ => None,
        };
        match action {
            RowAction::None => {}
            RowAction::Collapse => {
                let layout_pending = self.configured_pill_size.is_some()
                    && self.configured_pill_size != Some(self.layer_specs()[0].wire_size());
                if layout_pending && self.row.has_pending_visible() {
                    self.row.complete_session_deferred(now_ms);
                } else {
                    self.row.complete_session(now_ms);
                }
                self.refresh_allocation_band(now_ms, true);
                let events = self
                    .router
                    .settle_band(&self.row, &self.typed_config, now_ms);
                self.apply_route_events(events, now_ms);
            }
            RowAction::SettleBand => {
                self.refresh_allocation_band(now_ms, true);
                let events = self
                    .router
                    .settle_band(&self.row, &self.typed_config, now_ms);
                self.apply_route_events(events, now_ms);
            }
            RowAction::RebuildDock => {
                if let Some(position) = self.row.move_snap_pos().map(ToString::to_string) {
                    self.state.set_position(&position);
                }
                self.rebuild_row();
                self.clear_move_mode_state(now_ms.max(0.0) as u64);
                self.clear_row_cursor_state(now_ms);
                match cause {
                    MoveExitCause::Pointer { x, y } => {
                        let (x, y) = self.moved_pointer(old_origin, x, y);
                        self.prepare_pointer_after_move(x, y, now_ms);
                        let events =
                            self.router
                                .rearm_after_move(&self.row, &self.typed_config, now_ms);
                        self.apply_route_events(events, now_ms);
                    }
                    MoveExitCause::Touch => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                    }
                    MoveExitCause::Timeout | MoveExitCause::Explicit => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                    }
                }
                self.rearm_clock_after_move(now_ms, cause);
            }
            RowAction::ExitMoveMode => {
                self.clear_move_mode_state(now_ms.max(0.0) as u64);
                self.clear_row_cursor_state(now_ms);
                let events = match cause {
                    MoveExitCause::Pointer { x, y } => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                        let mut events =
                            self.router
                                .settle_band(&self.row, &self.typed_config, now_ms);
                        let (x, y) = self.moved_pointer(old_origin, x, y);
                        self.prepare_pointer_after_move(x, y, now_ms);
                        events.extend(self.router.rearm_after_move(
                            &self.row,
                            &self.typed_config,
                            now_ms,
                        ));
                        events
                    }
                    MoveExitCause::Touch => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                        self.router
                            .settle_band(&self.row, &self.typed_config, now_ms)
                    }
                    MoveExitCause::Timeout | MoveExitCause::Explicit => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                        self.router
                            .settle_band(&self.row, &self.typed_config, now_ms)
                    }
                };
                self.apply_route_events(events, now_ms);
                self.rearm_clock_after_move(now_ms, cause);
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
    use crate::app::{DockApp, MenuKind};
    use crate::state::OverflowMode;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_app::{
        AppEnv, AppIdentity, HostError, OutputEvent, OutputId, WindowBridge, WindowPresenter,
    };
    use tinshell_applets::domains::volume::{SpeakerKind, VolumeState};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_window::{SurfaceDimension, WindowKind};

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
        let mut app = DockApp::mount(
            AppEnv {
                identity: AppIdentity::development("dock", "dock"),
                paths,
            },
            &[],
        )
        .unwrap();
        let fake = std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
        app.external = fake.clone();
        app.models.external = Some(fake);
        app
    }

    fn point_for(app: &DockApp, name: &str) -> (f64, f64) {
        let icon = app.typed_config.layout.icon_size;
        let geometry = app.row.geometry();
        let slot = app.row.entry(name).unwrap().slot - app.router.band_start;
        let row_coord = slot + icon / 2.0;
        let grow_coord = if geometry.grow_dir < 0 {
            app.typed_config.layout.pill_height - icon / 2.0
        } else {
            icon / 2.0
        };
        match geometry.row_axis {
            crate::layout::Axis::X => (row_coord, grow_coord),
            crate::layout::Axis::Y => (grow_coord, row_coord),
        }
    }

    fn layer_bounds(
        spec: &tinshell_window::LayerSurfaceSpec,
        screen_w: f64,
        screen_h: f64,
    ) -> (f64, f64, f64, f64) {
        let (width, height) = spec.wire_size();
        let width = f64::from(width);
        let height = f64::from(height);
        let margins = spec.margins;
        let x = if spec.anchors.contains(tinshell_window::Anchors::LEFT) {
            f64::from(margins.left)
        } else if spec.anchors.contains(tinshell_window::Anchors::RIGHT) {
            screen_w - f64::from(margins.right) - width
        } else {
            (screen_w - width) / 2.0
        };
        let y = if spec.anchors.contains(tinshell_window::Anchors::TOP) {
            f64::from(margins.top)
        } else if spec.anchors.contains(tinshell_window::Anchors::BOTTOM) {
            screen_h - f64::from(margins.bottom) - height
        } else {
            (screen_h - height) / 2.0
        };
        (x, y, width, height)
    }

    #[test]
    fn dock_window_bindings_set_explicit_input_regions_for_hidden_and_open_layers() {
        let mut app = app("bindings");
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert_eq!(bindings.len(), 3);
        assert_eq!(bindings[0].key, "pill");
        assert_eq!(bindings[1].key, "menu");
        assert_eq!(bindings[2].key, "corner");
        assert!(
            bindings[0]
                .input_region
                .as_ref()
                .is_some_and(|region| !region.is_empty())
        );
        assert!(
            bindings[1]
                .input_region
                .as_ref()
                .is_some_and(InputRegion::is_empty),
            "closed menu needs an explicit empty input region"
        );
        assert!(
            bindings[2]
                .input_region
                .as_ref()
                .is_some_and(InputRegion::is_empty),
            "idle corner needs an explicit empty input region"
        );

        app.menus.open = Some(MenuKind::Wifi);
        app.sync_open_menu_panel();
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        let menu = bindings[1].input_region.as_ref().unwrap();
        let panel = app.menus.panel_rect.unwrap();
        assert!(panel.x > 0.0 && panel.y > 0.0);
        assert_eq!(menu_extent(&app), (560, 296));
        assert!(menu.contains(panel.x.round() as i32 + 1, panel.y.round() as i32 + 1));
        assert!(menu.contains(
            (panel.x + panel.width).round() as i32 - 1,
            (panel.y + panel.height).round() as i32 - 1
        ));
        assert!(!menu.contains(0, 0));

        app.menus.open = Some(MenuKind::ScreengrabCapture);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        let overlay = bindings[1].input_region.as_ref().unwrap();
        assert!(overlay.contains(0, 0));
        assert!(overlay.contains(141, 39));
        assert!(!overlay.contains(142, 40));

        app.menus.close();
        app.row.set_panel_open("volume", true);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        let corner = bindings[2].input_region.as_ref().unwrap();
        assert!(corner.contains(0, 0));
        assert!(corner.contains(159, 159));
        assert!(!corner.contains(160, 160));

        app.row.set_panel_open("volume", false);
        app.row.set_dock_visible(false, 0.0);
        app.router.set_ghosted(true, 0.0);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert!(
            bindings[0]
                .input_region
                .as_ref()
                .is_some_and(InputRegion::is_empty),
            "ghosted pill must not intercept pointer input"
        );
    }

    #[test]
    fn menu_layer_reflows_with_rows_and_shrinks_empty_without_stale_region() {
        let mut app = app("menu-layer-size");
        assert_eq!(app.window_content_extent("pill"), None);
        let generation = app.window_content_generation("menu");
        app.menus.open = Some(MenuKind::Wifi);
        app.sync_open_menu_panel();
        assert_ne!(app.window_content_generation("menu"), generation);
        let one_row = app.menus.panel_rect.unwrap();
        assert_eq!(one_row.height, 56.0);
        assert_eq!(menu_extent(&app), (560, 296));
        app.models.wifi.enabled = true;
        app.models.wifi.connected = false;
        app.models.wifi.scanned = true;
        app.models.wifi.networks = (0..10)
            .map(|index| crate::menu::WifiNet {
                ssid: format!("Net{index}"),
                signal: 50,
                security: "wpa".into(),
                in_use: false,
            })
            .collect();
        app.sync_open_menu_panel();
        let overflow = menu_extent(&app);
        assert_eq!(overflow, (560, 296));
        let panel = app.menus.panel_rect.unwrap();
        assert_eq!(panel.height, 296.0);
        let menu_region = <DockApp as WindowApplication>::window_bindings(&app)[1]
            .input_region
            .clone()
            .unwrap();
        assert!(menu_region.contains(panel.x.round() as i32 + 1, panel.y.round() as i32 + 1));
        assert!(!menu_region.contains(0, 0));

        app.menus.panel_rect = None;
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert_eq!(app.window_content_extent("menu"), None);
        app.menus.open = Some(MenuKind::ScreengrabCapture);
        assert_eq!(app.window_content_extent("menu"), None);
        assert!(
            bindings[1]
                .input_region
                .as_ref()
                .is_some_and(InputRegion::is_empty),
            "empty menu layer keeps no stale clickable area"
        );
    }

    #[test]
    fn pill_render_fills_configured_band_and_positions_visible_entries_at_their_slots() {
        let mut app = app("pill-band");
        app.apply_overflow_mode(OverflowMode::Auto);
        app.set_screen_size(1440.0, 900.0);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.tick(500);
        let old_start = app.router.band_start;
        let old_len = app.router.band_len;
        app.router.band_start = 1038.0;
        app.router.band_len = 394.0;
        app.router.band_applied_start = 1038.0;
        app.router.band_applied_len = 394.0;
        let mut surface = app.render_window("pill", 394, 140, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (394, 140));
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let alpha_at = |data: &[u8], x: usize, y: usize| -> u8 { data[y * stride + x * 4 + 3] };
        let mut painted_right = 0u64;
        for y in 0..34 {
            for x in 300..394 {
                painted_right += u64::from(alpha_at(&data, x, y));
            }
        }
        assert!(painted_right > 0, "visible entries missing from band");
        let mut painted_left = 0u64;
        for y in 0..140 {
            for x in 0..200 {
                painted_left += u64::from(alpha_at(&data, x, y));
            }
        }
        assert_eq!(painted_left, 0, "hidden band area must stay transparent");
        app.router.band_start = old_start;
        app.router.band_len = old_len;
    }

    struct FramePresenter {
        next: u32,
        specs: BTreeMap<WindowId, (u32, u32)>,
        surface_sizes: BTreeMap<WindowId, (u32, u32)>,
        pending_configure: Vec<(WindowId, u32, u32)>,
        last_attempt: BTreeMap<WindowId, u64>,
        frames: Vec<(WindowId, u32, u32, u64, bool)>,
        attempts: Vec<(u32, u32, u64)>,
        duplicate_attempts: u32,
    }

    impl FramePresenter {
        fn new() -> Self {
            Self {
                next: 0,
                specs: BTreeMap::new(),
                surface_sizes: BTreeMap::new(),
                pending_configure: Vec::new(),
                last_attempt: BTreeMap::new(),
                frames: Vec::new(),
                attempts: Vec::new(),
                duplicate_attempts: 0,
            }
        }

        fn configure(&mut self, window: WindowId, width: u32, height: u32) {
            self.surface_sizes.insert(window, (width, height));
        }

        fn take_configured(&mut self) -> Vec<(WindowId, u32, u32)> {
            std::mem::take(&mut self.pending_configure)
        }
    }

    fn test_spec_size(spec: &WindowSpec) -> (u32, u32) {
        match &spec.kind {
            WindowKind::Layer(layer) => {
                let width = match layer.width {
                    SurfaceDimension::Px(value) => value,
                    SurfaceDimension::Auto => 0,
                };
                let height = match layer.height {
                    SurfaceDimension::Px(value) => value,
                    SurfaceDimension::Auto => 0,
                };
                (width, height)
            }
            _ => (0, 0),
        }
    }

    impl WindowPresenter for FramePresenter {
        fn outputs(&self) -> Vec<OutputInfo> {
            Vec::new()
        }

        fn create_window(&mut self, spec: WindowSpec, _scale: i32) -> Result<WindowId, HostError> {
            self.next += 1;
            let id = WindowId(self.next);
            self.specs.insert(id, test_spec_size(&spec));
            Ok(id)
        }

        fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError> {
            let width = surface.width() as u32;
            let height = surface.height() as u32;
            if self
                .pending_configure
                .iter()
                .any(|(pending, _, _)| *pending == window)
            {
                return Ok(());
            }
            if let Some(target) = self.surface_sizes.get(&window).copied()
                && (width, height) != target
            {
                return Ok(());
            }
            let stride = surface.stride() as usize;
            let mut hash = 0xcbf29ce484222325u64;
            let mut right_edge = false;
            surface
                .with_data(|data| {
                    for byte in &data[..stride * height as usize] {
                        hash ^= u64::from(*byte);
                        hash = hash.wrapping_mul(0x100000001b3);
                    }
                    right_edge = (0..height as usize)
                        .any(|y| data[y * stride + (width as usize - 1) * 4 + 3] > 0);
                })
                .unwrap();
            if self.last_attempt.get(&window) == Some(&hash) {
                self.duplicate_attempts += 1;
            }
            self.last_attempt.insert(window, hash);
            self.attempts.push((width, height, hash));
            self.frames.push((window, width, height, hash, right_edge));
            Ok(())
        }

        fn set_input_region(
            &mut self,
            _window: WindowId,
            _region: &tinshell_window::InputRegion,
        ) -> Result<(), HostError> {
            Ok(())
        }

        fn set_keyboard_mode(
            &mut self,
            _window: WindowId,
            _mode: tinshell_window::KeyboardInteractivity,
        ) -> Result<(), HostError> {
            Ok(())
        }

        fn set_visible(&mut self, _window: WindowId, _visible: bool) -> Result<(), HostError> {
            Ok(())
        }

        fn destroy_window(&mut self, _window: WindowId) -> Result<(), HostError> {
            Ok(())
        }

        fn update_window_spec(
            &mut self,
            window: WindowId,
            spec: &WindowSpec,
        ) -> Result<bool, HostError> {
            let size = test_spec_size(spec);
            let previous = self.specs.insert(window, size);
            if previous != Some(size) && self.surface_sizes.contains_key(&window) {
                self.pending_configure.push((window, size.0, size.1));
            }
            Ok(true)
        }
    }

    #[test]
    fn first_overflow_open_after_mount_uses_the_preallocated_pill_extent() {
        let mut app = app("first-overflow-prealloc");
        app.tick(1);
        let icon = app.typed_config.layout.icon_size;
        let (alloc_start, alloc_end) = app.row.allocation_band(icon).unwrap();
        let initial = app.layer_specs()[0].clone();
        let (width, height) = initial.wire_size();
        assert_eq!(width, (alloc_end - alloc_start).round() as u32);
        assert_eq!(initial.margins.left, alloc_start.round() as i32);
        assert_eq!(
            f64::from(width) + alloc_start.round(),
            app.screen_size.0 - app.row.geometry().margin.right
        );

        let mut bridge = WindowBridge::new(1.0);
        let mut presenter = FramePresenter::new();
        bridge.sync(&mut presenter, &app).unwrap();
        let pill = bridge.window_id("pill").unwrap();
        presenter.configure(pill, width, height);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: pill,
                    width,
                    height,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.frames[0].1, width);
        assert_eq!(presenter.frames[0].2, height);
        presenter.frames.clear();
        presenter.attempts.clear();
        presenter.duplicate_attempts = 0;

        let (x, y) = applet_point(&app, "overflow");
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: pill,
                    kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                    source: RuntimeInputSource::Pointer,
                    x,
                    y,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert!(app.row.is_revealing());
        let revealed = app.layer_specs()[0].clone();
        assert_eq!(revealed.wire_size(), initial.wire_size());
        assert_eq!(revealed.margins, initial.margins);
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(
            presenter.take_configured().is_empty(),
            "first reveal must not resize the preallocated pill layer"
        );
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        let (_, frame_w, frame_h, _, right_edge) = presenter.frames[0];
        assert_eq!((frame_w, frame_h), (width, height));
        assert!(
            right_edge,
            "first reveal frame must keep the dock right edge"
        );
    }

    #[test]
    fn top_right_hover_reveal_keeps_anchor_extent_and_v1_timeline() {
        let mut app = app("reveal-hover-frames");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.models.wifi.hidden = false;
        app.models.tablet_seeded = true;
        app.models.tablet = false;
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        let resting = app.layer_specs()[0].clone();
        let (alloc_start, alloc_end) = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let alloc_width = (alloc_end - alloc_start).round() as u32;
        assert_eq!(resting.wire_size(), (alloc_width, 140));
        assert_eq!(resting.margins.left, alloc_start.round() as i32);
        let geometry = app.row.geometry().clone();
        let before = app.row.compute_offsets_for(&geometry, false);
        let after = app.row.compute_offsets_for(&geometry, true);
        let fanout: Vec<(String, f64, f64)> = after
            .iter()
            .filter_map(|(name, target)| {
                let start = before.get(name).copied()?;
                ((target - start).abs() >= 0.5).then(|| (name.clone(), start, *target))
            })
            .collect();
        assert_eq!(fanout.len(), 8);
        let overflow_slot = app.row.entry("overflow").unwrap().slot;
        assert_eq!(overflow_slot, 1318.0);

        let mut bridge = WindowBridge::new(1.0);
        let mut presenter = FramePresenter::new();
        bridge.sync(&mut presenter, &app).unwrap();
        let pill = bridge.window_id("pill").unwrap();
        let (rest_w, rest_h) = resting.wire_size();
        presenter.configure(pill, rest_w, rest_h);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: pill,
                    width: rest_w,
                    height: rest_h,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        presenter.frames.clear();
        presenter.attempts.clear();
        presenter.duplicate_attempts = 0;

        let (x, y) = applet_point(&app, "overflow");
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            1_000,
        );
        let mut t = 1_000u64;
        let mut reveal_start: Option<u64> = None;
        let mut paced_frames = 0usize;
        let mut immediate_tick = false;
        let mut last_fingerprints: BTreeMap<&'static str, u64> = BTreeMap::new();
        for _ in 0..90 {
            t = if immediate_tick {
                t + 1
            } else {
                app.next_deadline_ms().unwrap_or(t + 16).max(t + 1)
            };
            immediate_tick = false;
            app.tick(t);
            for (key, fingerprint) in app.scene_window_fingerprints() {
                if last_fingerprints.insert(key, fingerprint) != Some(fingerprint)
                    && let Some(window) = bridge.window_id(key)
                {
                    bridge.mark_window_dirty(window);
                }
            }
            bridge.sync(&mut presenter, &app).unwrap();
            if bridge.has_dirty() {
                let before_frames = presenter.frames.len();
                bridge.present_dirty(&mut presenter, &mut app).unwrap();
                let configured = presenter.take_configured();
                let was_resized = !configured.is_empty();
                for (id, width, height) in configured {
                    presenter.configure(id, width, height);
                    bridge
                        .handle_event(
                            &mut presenter,
                            &mut app,
                            &WindowEvent::Configure {
                                window: id,
                                width,
                                height,
                            },
                        )
                        .unwrap();
                }
                if was_resized {
                    immediate_tick = true;
                }
                if presenter.frames.len() > before_frames {
                    let Some((_, width, height, _, right_edge)) = presenter.frames.last().cloned()
                    else {
                        unreachable!()
                    };
                    let spec = app.layer_specs()[0].clone();
                    let (spec_w, spec_h) = spec.wire_size();
                    assert_eq!(
                        (width, height),
                        (spec_w, spec_h),
                        "t={t}: buffer must match layer extent"
                    );
                    assert!(right_edge, "t={t}: right edge must stay painted");
                    if let Some(start) = reveal_start {
                        let rel = t.saturating_sub(start) as f64;
                        assert_eq!(
                            app.row.entry("overflow").unwrap().slot,
                            overflow_slot,
                            "t={t}: overflow anchor moved"
                        );
                        let band_start = app.router.band_start;
                        let band_len = app.router.band_len;
                        let icon = app.typed_config.layout.icon_size;
                        assert!(
                            (app.row.entry("wifi").unwrap().slot + icon - band_start - band_len)
                                .abs()
                                <= 0.5,
                            "t={t}: right visible block drifted from band right edge"
                        );
                        if rel < 300.0 {
                            let slot_ease = 1.0 - (1.0 - rel / 300.0).powi(3);
                            let appear_ease = (rel / 300.0).powi(3);
                            for (name, from, to) in &fanout {
                                let entry = app.row.entry(name).unwrap();
                                let expected_slot = from + (to - from) * slot_ease;
                                assert!(
                                    (entry.slot - expected_slot).abs() <= 0.02,
                                    "t={t} {name}: slot {} != v1 {expected_slot}",
                                    entry.slot
                                );
                                assert!(
                                    (entry.appear - appear_ease).abs() <= 0.002,
                                    "t={t} {name}: appear {} != v1 {appear_ease}",
                                    entry.appear
                                );
                            }
                        } else {
                            for (name, _, to) in &fanout {
                                let entry = app.row.entry(name).unwrap();
                                assert!((entry.slot - to).abs() <= 0.02);
                                assert!(entry.appear >= 0.999);
                            }
                        }
                        paced_frames += 1;
                    }
                }
            }
            if reveal_start.is_none() && app.row.is_revealing() {
                reveal_start = Some(t);
                assert_eq!(app.layer_specs()[0].wire_size(), (alloc_width, 140));
            }
            if let Some(start) = reveal_start
                && t >= start + 320
                && !app.row.is_revealing()
                && !app.row.is_animating()
            {
                break;
            }
        }
        let start = reveal_start.expect("reveal did not begin");
        assert!(t >= start + 300, "reveal ended early at t={t}");
        assert!(paced_frames >= 15, "too few reveal frames: {paced_frames}");
        assert_eq!(
            presenter.duplicate_attempts, 0,
            "held/duplicate frame during reveal"
        );
        assert_eq!(app.layer_specs()[0].wire_size(), (alloc_width, 140));
        assert_eq!(
            app.router.band_start.round() as i32,
            alloc_start.round() as i32
        );
        assert_eq!(app.router.band_len.round() as u32, alloc_width);
        for (name, _, to) in &fanout {
            let entry = app.row.entry(name).unwrap();
            assert!((entry.slot - to).abs() <= 0.02);
            assert!(entry.appear >= 0.999);
        }
    }

    #[test]
    fn overflow_reveal_keeps_preallocated_target_band_before_animation() {
        let mut app = app("reveal-band");
        app.set_screen_size(1440.0, 900.0);
        app.commit_position("top-right");
        app.apply_overflow_mode(OverflowMode::Auto);
        app.sync_model_visibility();
        let resting_start = app.router.band_start;
        let resting_len = app.router.band_len;
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        let (x, y) = applet_point(&app, "overflow");
        let routed = app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            0,
        );
        assert!(routed.iter().any(
            |event| matches!(event, RouteEvent::PressOpen { name, .. } if name == "overflow")
        ));
        assert!(app.row.is_revealing());
        assert_eq!(app.router.band_len, resting_len);
        assert_eq!(app.router.band_start, resting_start);
        assert_eq!(app.router.band_start + app.router.band_len, 1432.0);
        let spec = app.layer_specs()[0].wire_size();
        let rendered = app.render_window("pill", spec.0, spec.1, 1.0).unwrap();
        assert_eq!((rendered.width() as u32, rendered.height() as u32), spec);
    }

    #[test]
    fn mode_change_animation_updates_band_intermediate_frames_and_input() {
        let mut app = app("mode-anim");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        let resting_start = app.router.band_start;
        let resting_len = app.router.band_len;
        let icon = app.typed_config.layout.icon_size;

        app.apply_overflow_mode_at(OverflowMode::Show, 1_000);
        assert!(app.row.is_animating());
        assert_eq!(app.router.band_len, resting_len);
        assert_eq!(app.router.band_start, resting_start);
        let deadline = app.next_deadline_ms().expect("mode frame deadline");
        assert!(deadline <= 1_020, "deadline {deadline}");
        let volume = app.row.entry("volume").unwrap().clone();
        assert!(!volume.hidden);
        assert_eq!(volume.appear, 0.0);
        app.tick(1_150);
        let mid = app.row.entry("volume").unwrap().clone();
        assert_eq!(mid.appear, 0.0);
        app.tick(2_050);
        let mid = app.row.entry("volume").unwrap().clone();
        assert!(mid.appear > 0.0 && mid.appear < 1.0);
        app.tick(2_200);
        assert!(!app.row.is_animating());
        let volume = app.row.entry("volume").unwrap().clone();
        assert_eq!(volume.appear, 1.0);
        assert!(
            app.router
                .hit(
                    &app.row,
                    &app.typed_config,
                    volume.slot - app.router.band_start + icon / 2.0,
                    icon / 2.0
                )
                .is_some()
        );

        app.apply_overflow_mode_at(OverflowMode::Hide, 3_000);
        assert!(app.row.is_animating());
        let wifi = app.row.entry("wifi").unwrap().clone();
        assert!(!wifi.hidden && wifi.suppressed);
        assert!(
            app.router
                .hit(
                    &app.row,
                    &app.typed_config,
                    wifi.slot - app.router.band_start + icon / 2.0,
                    icon / 2.0
                )
                .is_none()
        );
        app.tick(3_300);
        assert!(app.row.is_animating());
        app.tick(3_600);
        assert!(!app.row.is_animating());
        assert!(app.row.entry("wifi").unwrap().hidden);
        assert_eq!(app.router.band_len, resting_len);
        assert!(app.row.next_deadline_ms(3_600.0).is_none());
    }

    #[test]
    fn show_mode_top_right_orders_applets_then_overflow_clock() {
        let mut app = app("show-top-right-order");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("top-right");
        app.models.tablet_seeded = true;
        app.models.tablet = false;
        app.sync_model_visibility();
        app.tick(1_000);
        let expected: Vec<String> = app
            .typed_config
            .applets
            .iter()
            .filter(|name| *name != "workspaces" && *name != "keyboard")
            .cloned()
            .chain(["overflow".to_string()])
            .collect();
        let geometry = app.row.geometry().clone();
        let slots = crate::layout::row_offsets(
            &geometry,
            expected.len(),
            1440.0,
            900.0,
            &app.typed_config.layout,
        );
        let offsets = app.row.compute_offsets_for(&geometry, false);
        let overflow_slot = offsets["overflow"];
        for (name, slot) in expected.iter().zip(slots.iter()) {
            assert_eq!(offsets[name], *slot, "top-right show {name} slot");
            let entry = app.row.entry(name).unwrap();
            assert!(!entry.hidden, "top-right show {name} visible");
            assert_eq!(entry.slot, *slot, "top-right show {name} entry");
        }
        assert!(
            expected
                .iter()
                .filter(|name| *name != "overflow")
                .all(|name| offsets[name] < overflow_slot),
            "all applets sit left of the overflow clock on a right dock"
        );
        for name in ["workspaces", "keyboard"] {
            assert_eq!(offsets[name], overflow_slot);
            assert!(app.row.entry(name).unwrap().hidden);
        }
        let mut painted: Vec<(f64, String)> = expected
            .iter()
            .map(|name| (offsets[name], name.clone()))
            .collect();
        painted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
        assert_eq!(order, expected);
        assert_eq!(app.router.band_start + app.router.band_len, 1432.0);
        assert_eq!(*slots.last().unwrap(), overflow_slot);
    }

    #[test]
    fn move_mode_drag_snaps_persists_and_double_click_rebuilds() {
        let mut app = app("move-drag");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        let icon = app.typed_config.layout.icon_size;
        app.run_step_action("overflow", 3, 1_000);
        assert!(app.row.is_move_mode());
        assert_eq!(app.layer_specs()[0].wire_size().0 as f64, icon);
        let start_margins = app.layer_specs()[0].margins;
        let (x, y) = point_for(&app, "overflow");

        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_000,
        );
        send_pointer(&mut app, PointerKind::Motion, x, y - 700.0, 1_050);
        assert!(app.row.is_moving_drag());
        assert_ne!(app.layer_specs()[0].margins, start_margins);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y - 700.0,
            1_100,
        );
        let snap = app.row.move_snap_pos().expect("snap target").to_string();
        assert_ne!(snap, "bottom-middle");
        assert_eq!(app.state.position(), snap);
        assert!(app.row.is_move_mode());
        let fly_end = 1_100 + app.typed_config.timing.move_snap.ceil() as u64 + 5;
        app.tick(fly_end);
        assert!(app.row.is_move_mode());

        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            2_000,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            2_050,
        );
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            2_100,
        );
        assert!(!app.row.is_move_mode());
        assert_eq!(app.row.geometry().position, snap);
        assert!(!app.move_pointer_down);
        assert_eq!(app.state.position(), snap);
        assert!(app.layer_specs()[0].wire_size().0 as f64 > icon);
    }

    #[test]
    fn move_mode_double_click_cancels_and_timeout_rebuilds_at_committed_edge() {
        let mut app = app("move-cancel");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        let icon = app.typed_config.layout.icon_size;
        app.run_step_action("overflow", 3, 1_000);
        let (x, y) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_000,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_050,
        );
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_100,
        );
        assert!(!app.row.is_move_mode());
        assert_eq!(app.row.geometry().position, "bottom-middle");
        assert_eq!(app.state.position(), "bottom-middle");
        assert!(app.layer_specs()[0].wire_size().0 as f64 > icon);

        app.run_step_action("overflow", 3, 2_000);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            2_000,
        );
        send_pointer(&mut app, PointerKind::Motion, x, y - 700.0, 2_050);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y - 700.0,
            2_100,
        );
        let snap = app.row.move_snap_pos().expect("snap target").to_string();
        let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
        app.tick(2_100 + timeout + 1);
        assert!(!app.row.is_move_mode());
        assert_eq!(app.row.geometry().position, snap);
        assert_eq!(app.state.position(), snap);
    }

    #[test]
    fn move_mode_drag_clears_double_click_and_held_pointer_suspends_timeout() {
        let mut app = app("move-grab");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.run_step_action("overflow", 3, 1_000);
        let (x, y) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_000,
        );
        send_pointer(&mut app, PointerKind::Motion, x, y - 300.0, 1_040);
        assert!(app.row.is_moving_drag());
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y - 300.0,
            1_100,
        );
        let snap = app.row.move_snap_pos().expect("snap target").to_string();
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_150,
        );
        assert!(app.row.is_move_mode());
        assert!(app.move_pointer_down);
        let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
        app.tick(1_150 + timeout + 500);
        assert!(app.row.is_move_mode(), "held pointer suspends timeout");
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            6_000,
        );
        assert!(app.row.is_move_mode());
        app.tick(6_000 + timeout + 1);
        assert!(!app.row.is_move_mode());
        assert_eq!(app.row.geometry().position, snap);
        assert_eq!(app.state.position(), snap);
    }

    #[test]
    fn move_mode_touch_double_tap_cancels_but_drag_clears_press() {
        let mut app = app("move-touch");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.run_step_action("overflow", 3, 1_000);
        assert!(app.row.is_move_mode());
        let (x, y) = point_for(&app, "overflow");
        send_touch(&mut app, TouchPhase::Down, x, y, 1_000);
        send_touch(&mut app, TouchPhase::Up, x, y, 1_040);
        assert!(app.row.is_move_mode());
        send_touch(&mut app, TouchPhase::Down, x, y, 1_100);
        assert!(!app.row.is_move_mode());
        assert_eq!(app.row.geometry().position, "bottom-middle");
        assert_eq!(app.state.position(), "bottom-middle");
        assert!(!app.move_pointer_down);

        app.run_step_action("overflow", 3, 2_000);
        send_touch(&mut app, TouchPhase::Down, x, y, 2_000);
        send_touch(&mut app, TouchPhase::Motion, x, y + 40.0, 2_020);
        send_touch(&mut app, TouchPhase::Up, x, y + 40.0, 2_060);
        send_touch(&mut app, TouchPhase::Down, x, y, 2_200);
        assert!(app.row.is_move_mode(), "a touch drag is not a double tap");
    }

    #[test]
    fn move_mode_drag_press_requires_the_overflow_disc() {
        let mut app = app("move-hit");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.run_step_action("overflow", 3, 1_000);
        assert!(app.row.is_move_mode());
        let icon = app.typed_config.layout.icon_size;
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            icon / 2.0,
            icon / 2.0,
            1_010,
        );
        assert!(!app.move_pointer_down);
        send_touch(&mut app, TouchPhase::Down, icon / 2.0, icon / 2.0, 1_020);
        assert!(!app.move_pointer_down);
        let (x, y) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_030,
        );
        assert!(app.move_pointer_down);
    }

    #[test]
    fn move_cancel_rearms_hover_on_the_stationary_overflow_applet() {
        let mut app = app("move-rearm");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick(500);
        app.router.note_geometry_commit(-1_000.0);
        let (ox, oy) = point_for(&app, "overflow");
        send_pointer(&mut app, PointerKind::Enter, ox, oy, 550);
        app.tick(610);
        assert!(app.row.is_overflow_panel_open());

        app.run_step_action("overflow", 3, 1_000);
        assert!(app.row.is_move_mode());
        assert!(app.row.is_overflow_panel_open());
        assert!(app.live.panel.closing);
        app.tick(1_400);
        assert!(!app.row.is_overflow_panel_open());
        let icon = app.typed_config.layout.icon_size;
        let x = icon / 2.0;
        let y = icon / 2.0;
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_500,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_540,
        );
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_580,
        );
        assert!(!app.row.is_move_mode());
        assert!(
            app.row.is_overflow_panel_open(),
            "the applet under the stationary cursor opens after cancel"
        );
    }

    #[test]
    fn rapid_pointer_sweep_opens_every_crossed_applet_without_waiting() {
        let mut app = app("fast-sweep");
        app.apply_overflow_mode(OverflowMode::Show);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        let names: Vec<String> = ["volume", "brightness", "wifi", "workspaces"]
            .into_iter()
            .filter(|name| app.row.entry(name).is_some_and(|entry| !entry.hidden))
            .map(str::to_string)
            .collect();
        assert!(names.len() >= 2);
        let (first_x, y) = point_for(&app, &names[0]);
        send_pointer(&mut app, PointerKind::Enter, first_x, y, 1_000);
        let mut now = 1_000;
        for name in names.iter().skip(1) {
            now += 8;
            let (x, _) = point_for(&app, name);
            send_pointer(&mut app, PointerKind::Motion, x, y, now);
            assert_eq!(
                app.panel_hub.current(),
                Some(name.as_str()),
                "{name} x={x} hover={} router={} entries={:?}",
                app.router.hover_target.as_deref().unwrap_or("null"),
                app.router.route_state_debug(&app.row, &app.typed_config),
                app.row
                    .entries()
                    .iter()
                    .map(|entry| (entry.name.as_str(), entry.slot, entry.hidden))
                    .collect::<Vec<_>>()
            );
            assert!(
                app.row.entry(name).unwrap().panel_open,
                "{name} opens immediately on a fast crossing"
            );
        }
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
                modifiers: Default::default(),
                serial: None,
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
        app.handle_window_event(
            &WindowEvent::Touch {
                window,
                phase: TouchPhase::Up,
                id: 4,
                x,
                y,
            },
            200,
        );
        app.tick(5200);
        assert!(
            app.panel_hub.is_open(),
            "touch auto-close waits the leave grace"
        );
        assert_eq!(app.live.panel.leave_deadline_ms, Some(5420.0));
        app.tick(5420);
        assert!(app.live.panel.closing);
        app.tick(5570);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        app.tick(5720);
        assert!(!app.panel_hub.is_open());
        assert!(app.row.entry("wifi").is_some());
    }

    #[test]
    fn hover_enter_opens_immediately_and_focus_is_tracked() {
        let mut app = app("focus");
        app.apply_overflow_mode(OverflowMode::Show);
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
        let routed = app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            10,
        );
        assert!(
            !routed
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
        assert_eq!(app.panel_hub.current(), None);
        app.tick(70);
        assert_eq!(app.panel_hub.current(), Some("wifi"));
        assert!(app.row.entry("wifi").unwrap().panel_open);
        app.handle_window_event(
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: false,
            },
            20,
        );
        assert!(!app.input_focused());
        assert_eq!(app.focused_window(), None);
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
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: info,
                change: Default::default(),
            }),
            0,
        );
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
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: rotated,
                change: Default::default(),
            }),
            0,
        );
        assert_eq!(app.screen_size, (900.0, 1440.0));
    }

    #[test]
    fn output_transform_reflows_layers_offsets_and_input_end_to_end() {
        let mut app = app("output-reflow");
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Normal,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            0,
        );
        let before_spec = app.layer_specs()[0].clone();
        let before_offsets = app.row.compute_offsets();
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Rotate90,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            100,
        );
        assert_eq!(app.screen_size, (900.0, 1440.0));
        assert_eq!(app.row.screen_size(), (900.0, 1440.0));
        assert_eq!(app.row.geometry().position, "top-right");
        let after_spec = app.layer_specs()[0].clone();
        assert_eq!(after_spec.anchors, before_spec.anchors);
        assert_eq!(after_spec.margins.right, before_spec.margins.right);
        let (pill_w, pill_h) = after_spec.wire_size();
        assert_eq!(pill_h, 140);
        assert!(pill_w <= 900);
        assert_ne!(app.row.compute_offsets(), before_offsets);
        let extents = app
            .router
            .capture_region(&app.row, &app.typed_config)
            .extents()
            .expect("pill capture extents");
        assert!(extents.x >= 0 && extents.y >= 0);
        assert!(f64::from(extents.x) + f64::from(extents.width) <= 900.0 + 1.0);
        assert!(f64::from(extents.y) + f64::from(extents.height) <= 1440.0 + 1.0);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert!(
            bindings[0]
                .input_region
                .as_ref()
                .is_some_and(|region| !region.is_empty())
        );
        let mut surface = app
            .render_window("pill", pill_w.max(1), pill_h.max(1), 1.0)
            .unwrap();
        assert_eq!((surface.width(), surface.height()), (pill_w as i32, 140));
        assert!(rendered_alpha_sum(&mut surface) > 0);

        app.commit_position("left-middle");
        app.sync_model_visibility();
        app.tick(200);
        let vertical = app.layer_specs()[0].clone();
        assert!(vertical.anchors.contains(tinshell_window::Anchors::LEFT));
        assert_eq!(vertical.wire_size().0, 140);
        assert!(vertical.wire_size().1 <= 1440);

        app.menus.open = Some(MenuKind::ScreengrabCapture);
        app.menus.capture_video = false;
        let overlay = app.layer_specs()[1].clone();
        assert_eq!(overlay.wire_size(), (40, 142));
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        let region = bindings[1].input_region.as_ref().unwrap();
        assert!(region.contains(0, 0));
        assert!(region.contains(39, 141));
        assert!(!region.contains(40, 142));
    }

    #[test]
    fn output_rotation_during_move_mode_resets_drag_offsets() {
        let mut app = app("move-output-rotate");
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Normal,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            100,
        );
        app.run_step_action("overflow", 3, 200);
        assert!(app.row.is_move_mode());
        app.row.set_free_margins(120.0, 80.0);
        app.move_pointer_down = true;
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Rotate90,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            300,
        );
        assert!(app.row.is_move_mode());
        assert_eq!(app.row.geometry().position, "top-right");
        assert_ne!(app.row.free_margins(), (120.0, 80.0));
        assert!(!app.move_pointer_down);
        assert_eq!(app.screen_size, (900.0, 1440.0));
    }

    #[test]
    fn output_selection_prefers_origin_output_and_falls_back_after_removal() {
        let mut app = app("output-select");
        let external = OutputInfo {
            id: OutputId(2),
            x: 1920,
            y: 0,
            mode_width: 2560,
            mode_height: 1440,
            scale: 1,
            ..OutputInfo::default()
        };
        let laptop = OutputInfo {
            id: OutputId(5),
            x: 0,
            y: 0,
            mode_width: 1920,
            mode_height: 1200,
            scale: 1,
            ..OutputInfo::default()
        };
        app.apply_outputs(&[external.clone(), laptop.clone()]);
        assert_eq!(app.selected_output, Some(OutputId(5)));
        assert_eq!(app.screen_size, (1920.0, 1200.0));
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: laptop,
                change: tinshell_app::event::OutputChange::Removed,
            }),
            10,
        );
        assert_eq!(app.selected_output, Some(OutputId(2)));
        assert_eq!(app.screen_size, (2560.0, 1440.0));
    }

    #[test]
    fn logical_output_size_handles_fractional_scale_and_ignores_physical_mm_fallback() {
        let info = OutputInfo {
            mode_width: 2880,
            mode_height: 1800,
            scale: 2,
            transform: OutputTransform::Rotate90,
            ..OutputInfo::default()
        };
        assert_eq!(logical_output_size(&info), Some((900.0, 1440.0)));
        assert_eq!(
            logical_output_size_at_scale(&info, 1.5),
            Some((1200.0, 1920.0))
        );
        let millimetres_only = OutputInfo {
            physical_width: 344,
            physical_height: 194,
            ..OutputInfo::default()
        };
        assert_eq!(logical_output_size(&millimetres_only), None);
        for transform in [
            OutputTransform::Normal,
            OutputTransform::Rotate180,
            OutputTransform::Flipped,
            OutputTransform::Flipped180,
        ] {
            let info = OutputInfo {
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform,
                ..OutputInfo::default()
            };
            assert_eq!(logical_output_size(&info), Some((1440.0, 900.0)));
        }
        let stale_transform = OutputInfo {
            mode_width: 2880,
            mode_height: 1800,
            scale: 2,
            transform: OutputTransform::Normal,
            logical_width: Some(900.0),
            logical_height: Some(1440.0),
            ..OutputInfo::default()
        };
        assert_eq!(
            logical_output_size(&stale_transform),
            Some((900.0, 1440.0)),
            "xdg logical size wins over stale wl_output transform"
        );
        let fractional = OutputInfo {
            mode_width: 2880,
            mode_height: 1800,
            scale: 2,
            transform: OutputTransform::Rotate90,
            logical_width: Some(1200.0),
            logical_height: Some(1920.0),
            ..OutputInfo::default()
        };
        assert_eq!(logical_output_size(&fractional), Some((1200.0, 1920.0)));
    }

    #[test]
    fn live_soft_rotation_uses_xdg_logical_size_with_stale_transform() {
        let mut app = app("soft-portrait-rotation");
        app.apply_overflow_mode(crate::state::OverflowMode::Show);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Normal,
                    logical_width: Some(1440.0),
                    logical_height: Some(900.0),
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            1_000,
        );
        assert_eq!(app.screen_size, (1440.0, 900.0));
        let landscape = layer_bounds(&app.layer_specs()[0], 1440.0, 900.0);

        // Hyprland soft monitor-rule transform updates keep wl_output.transform
        // stale at Normal while zxdg_output_v1 reports the rotated logical size.
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Normal,
                    logical_width: Some(900.0),
                    logical_height: Some(1440.0),
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            2_000,
        );
        assert_eq!(app.screen_size, (900.0, 1440.0));
        assert_eq!(app.row.screen_size(), (900.0, 1440.0));
        assert_eq!(app.row.geometry().position, "top-right");
        assert_eq!(app.state.position(), "top-right");
        let portrait = layer_bounds(&app.layer_specs()[0], 900.0, 1440.0);
        assert!(
            portrait.0 >= 0.0
                && portrait.1 >= 0.0
                && portrait.0 + portrait.2 <= 900.0 + 0.001
                && portrait.1 + portrait.3 <= 1440.0 + 0.001,
            "portrait pill {portrait:?}"
        );
        assert_ne!(portrait.0, landscape.0);
        let region = app
            .router
            .capture_region(&app.row, &app.typed_config)
            .extents()
            .expect("portrait capture region");
        assert!(f64::from(region.x) >= 0.0 && f64::from(region.y) >= 0.0);
        assert!(f64::from(region.x) + f64::from(region.width) <= portrait.2 + 0.001);
        assert!(f64::from(region.y) + f64::from(region.height) <= portrait.3 + 0.001);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert!(
            bindings[0]
                .input_region
                .as_ref()
                .is_some_and(|region| !region.is_empty())
        );

        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Normal,
                    logical_width: Some(1440.0),
                    logical_height: Some(900.0),
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            3_000,
        );
        assert_eq!(app.screen_size, (1440.0, 900.0));
        let restored = layer_bounds(&app.layer_specs()[0], 1440.0, 900.0);
        assert_eq!(restored, landscape);
        assert_eq!(app.state.position(), "top-right");
    }

    #[test]
    fn rotated_and_flipped_portrait_outputs_keep_dock_menu_and_overlay_on_screen() {
        let transforms = [
            OutputTransform::Rotate90,
            OutputTransform::Rotate270,
            OutputTransform::Flipped90,
            OutputTransform::Flipped270,
        ];
        let mut app = app("portrait-outputs");
        let mut now = 1_000u64;
        for transform in transforms {
            app.handle_runtime_event(
                RuntimeEvent::Output(OutputEvent {
                    output: OutputInfo {
                        id: OutputId(1),
                        x: 0,
                        y: 0,
                        mode_width: 2880,
                        mode_height: 1800,
                        scale: 2,
                        transform,
                        ..OutputInfo::default()
                    },
                    change: Default::default(),
                }),
                now,
            );
            assert_eq!(app.screen_size, (900.0, 1440.0));
            assert_eq!(app.row.screen_size(), (900.0, 1440.0));
            let icon = app.typed_config.layout.icon_size;
            for position in crate::layout::POSITIONS {
                for mode in [
                    crate::state::OverflowMode::Auto,
                    crate::state::OverflowMode::Show,
                    crate::state::OverflowMode::Hide,
                ] {
                    now += 1_000;
                    app.apply_overflow_mode(mode);
                    app.commit_position(position);
                    app.sync_model_visibility();
                    app.tick(now);
                    assert_eq!(app.row.geometry().position, position);
                    assert_eq!(app.state.position(), position);
                    let geometry = app.row.geometry();
                    let screen_len = match geometry.row_axis {
                        crate::layout::Axis::X => 900.0,
                        crate::layout::Axis::Y => 1440.0,
                    };
                    for entry in app.row.entries() {
                        assert!(
                            entry.slot >= -0.001 && entry.slot + icon <= screen_len + 0.001,
                            "{position} {mode:?} {} slot {} outside {screen_len}",
                            entry.name,
                            entry.slot
                        );
                    }
                    let specs = app.layer_specs();
                    let (x, y, width, height) = layer_bounds(&specs[0], 900.0, 1440.0);
                    assert!(
                        x >= 0.0
                            && y >= 0.0
                            && x + width <= 900.0 + 0.001
                            && y + height <= 1440.0 + 0.001,
                        "{transform:?} {position} {mode:?} pill ({x},{y},{width},{height})"
                    );
                    assert_eq!(
                        specs[0].wire_size(),
                        match geometry.grow_axis {
                            crate::layout::Axis::Y => (app.router.band_len.round() as u32, 140),
                            crate::layout::Axis::X => (140, app.router.band_len.round() as u32),
                        }
                    );
                    let region = app
                        .router
                        .capture_region(&app.row, &app.typed_config)
                        .extents()
                        .expect("visible capture region");
                    let local_x = f64::from(region.x);
                    let local_y = f64::from(region.y);
                    let local_w = f64::from(region.width);
                    let local_h = f64::from(region.height);
                    assert!(
                        local_x >= 0.0
                            && local_y >= 0.0
                            && local_x + local_w <= width + 0.001
                            && local_y + local_h <= height + 0.001,
                        "{transform:?} {position} {mode:?} capture ({local_x},{local_y},{local_w},{local_h}) in ({width},{height})"
                    );
                    assert!(
                        x + local_x + local_w <= 900.0 + 0.001
                            && y + local_y + local_h <= 1440.0 + 0.001
                    );
                    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
                    assert!(
                        bindings[0]
                            .input_region
                            .as_ref()
                            .is_some_and(|region| !region.is_empty())
                    );
                }
            }

            app.menus.open = Some(MenuKind::Wifi);
            app.sync_open_menu_panel();
            let specs = app.layer_specs();
            let (mx, my, mw, mh) = layer_bounds(&specs[1], 900.0, 1440.0);
            assert!(
                mx >= 0.0 && my >= 0.0 && mx + mw <= 900.0 && my + mh <= 1440.0,
                "{transform:?} menu ({mx},{my},{mw},{mh})"
            );
            app.menus.open = Some(MenuKind::ScreengrabCapture);
            let specs = app.layer_specs();
            let (ox, oy, ow, oh) = layer_bounds(&specs[1], 900.0, 1440.0);
            assert!(
                ox >= 0.0 && oy >= 0.0 && ox + ow <= 900.0 && oy + oh <= 1440.0,
                "{transform:?} overlay ({ox},{oy},{ow},{oh})"
            );
            let bindings = <DockApp as WindowApplication>::window_bindings(&app);
            assert!(
                bindings[1]
                    .input_region
                    .as_ref()
                    .is_some_and(|region| !region.is_empty())
            );
            app.menus.close();
        }
        let fractional = OutputInfo {
            mode_width: 2880,
            mode_height: 1800,
            scale: 2,
            transform: OutputTransform::Rotate90,
            ..OutputInfo::default()
        };
        let (fw, fh) = logical_output_size_at_scale(&fractional, 1.5).unwrap();
        assert_eq!((fw, fh), (1200.0, 1920.0));
        app.set_screen_size(fw, fh);
        app.commit_position("right-bottom");
        app.sync_model_visibility();
        app.tick(now + 1_000);
        let (x, y, width, height) = layer_bounds(&app.layer_specs()[0], fw, fh);
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= fw + 0.001 && y + height <= fh + 0.001,
            "fractional right-bottom ({x},{y},{width},{height}) in {fw}x{fh}"
        );
    }

    #[test]
    fn live_rotation_during_overflow_reveal_reflows_entries_inside_portrait_output() {
        let mut app = app("rotate-reveal");
        app.apply_overflow_mode(crate::state::OverflowMode::Auto);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Normal,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            1_000,
        );
        app.tick(1_000);
        let icon = app.typed_config.layout.icon_size;
        assert!(app.row.begin_reveal(1_100.0));
        if let Some((start, end)) = app.row.revealed_band(icon) {
            app.router.provision_band(start, end, 1_100.0);
        }
        app.tick(1_150);
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform: OutputTransform::Rotate270,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            1_200,
        );
        app.tick(1_500);
        assert_eq!(app.screen_size, (900.0, 1440.0));
        assert_eq!(app.row.geometry().position, "top-right");
        assert_eq!(app.state.position(), "top-right");
        for entry in app.row.entries() {
            if entry.hidden {
                continue;
            }
            assert!(
                entry.slot >= -0.001 && entry.slot + icon <= 900.0 + 0.001,
                "{} slot {} outside rotated width",
                entry.name,
                entry.slot
            );
        }
        let (x, y, width, height) = layer_bounds(&app.layer_specs()[0], 900.0, 1440.0);
        assert!(x >= 0.0 && y >= 0.0 && x + width <= 900.0 + 0.001 && y + height <= 1440.0 + 0.001);
    }

    #[test]
    fn move_exit_paths_restore_overflow_clock() {
        let mut app = move_clock_app("move-touch-drag-exit");
        let (x, y) = point_for(&app, "overflow");
        let up = touch_drag_overflow(&mut app, x, y, 1_800);
        let snap_pos = app.row.move_snap_pos().expect("snap target").to_string();
        assert_ne!(snap_pos, "bottom-middle", "touch drag changed placement");
        let fly_end = up + app.typed_config.timing.move_snap.ceil() as u64 + 5;
        app.tick_with_clock(fly_end, Some(DialTime::fixed(8, 9, 12)));
        assert!(app.row.is_move_mode());
        let press_at = fly_end + 10;
        send_touch(&mut app, TouchPhase::Down, x, y, press_at);
        send_touch(&mut app, TouchPhase::Up, x, y, press_at + 40);
        send_touch(&mut app, TouchPhase::Down, x, y, press_at + 80);
        assert!(!app.row.is_move_mode(), "touch drag-drop commit exits");
        assert_eq!(app.state.position(), app.row.geometry().position);
        assert_eq!(app.row.geometry().position, snap_pos);
        assert_overflow_clock_crossfades_and_stays(
            &mut app,
            press_at + 80,
            "touch drag-drop commit",
        );

        let mut app = move_clock_app("move-touch-cancel-clock");
        let (x, y) = point_for(&app, "overflow");
        send_touch(&mut app, TouchPhase::Down, x, y, 1_800);
        send_touch(&mut app, TouchPhase::Up, x, y, 1_840);
        send_touch(&mut app, TouchPhase::Down, x, y, 1_880);
        assert!(!app.row.is_move_mode(), "touch double press cancels");
        assert_eq!(app.state.position(), "bottom-middle");
        assert_overflow_clock_crossfades_and_stays(&mut app, 1_880, "touch double-press cancel");

        let mut app = move_clock_app("move-touch-timeout-clock");
        let (x, y) = point_for(&app, "overflow");
        let up = touch_drag_overflow(&mut app, x, y, 1_800);
        let snap_pos = app.row.move_snap_pos().expect("snap target").to_string();
        let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
        let completion = up + timeout + 1;
        app.tick_with_clock(completion, Some(DialTime::fixed(8, 9, 20)));
        assert!(!app.row.is_move_mode(), "timeout exits move mode");
        assert_eq!(app.row.geometry().position, snap_pos);
        assert_eq!(app.state.position(), snap_pos);
        assert_overflow_clock_view_now(&app, "timeout after touch drag");

        let mut app = move_clock_app("move-escape-clock");
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            1_800,
        );
        assert!(!app.row.is_move_mode(), "escape cancels move mode");
        assert_overflow_clock_view_now(&app, "escape cancel");

        let mut app = move_clock_app("move-mode-toggle-clock");
        app.apply_overflow_mode(crate::state::OverflowMode::Auto);
        assert!(!app.row.is_move_mode(), "mode toggle exits move mode");
        assert_overflow_clock_view_now(&app, "mode toggle");
    }

    #[test]
    fn hide_mode_move_exit_paths_restore_clock_and_pointer_behavior() {
        let mut app = move_clock_app_with_mode("hide-move-timeout", OverflowMode::Hide);
        let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
        let completion = 1_000 + timeout;
        app.tick_with_clock(completion, Some(DialTime::fixed(8, 9, 20)));
        assert!(!app.row.is_move_mode(), "hide timeout exits move mode");
        assert_overflow_clock_view_now(&app, "hide timeout");
        assert!(app.router.last_pointer.is_none());
        assert!(app.router.hover_target.is_none());
        let later = completion + 800;
        app.tick_with_clock(later, Some(DialTime::fixed(8, 9, 21)));
        app.tick_with_clock(
            later + app.typed_config.appearance.clock.reappear_ms.ceil() as u64 + 20,
            Some(DialTime::fixed(8, 9, 23)),
        );
        assert_eq!(app.clock.fade, 1.0);
        assert_eq!(overflow_clock_fade(&app), 1.0);
        assert!(!app.row.is_revealed());
        assert!(!app.row.is_overflow_panel_open());

        let mut app = move_clock_app_with_mode("hide-pointer-over", OverflowMode::Hide);
        let (x, y) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_800,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_840,
        );
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_880,
        );
        assert!(!app.row.is_move_mode(), "pointer cancel exits move mode");
        assert_eq!(app.router.last_pointer, Some(point_for(&app, "overflow")));
        assert_eq!(app.router.hover_target.as_deref(), Some("overflow"));
        assert!(
            app.row.is_overflow_panel_open(),
            "pointer cancel over overflow opens the panel"
        );
        assert!(
            app.row.is_revealed(),
            "pointer cancel over overflow reveals hidden applets"
        );
        assert!(app.live.panel_open("overflow"));
        assert!(!app.live.is_closing("overflow"));
        assert!(app.clock.panel_toggled);
        assert!(app.clock.cursor_in_overflow);
        assert!(app.row.entry("overflow").unwrap().panel_open);
        assert!(
            app.clock.fade <= 0.01,
            "pointer cancel must not force clock while cursor opens overflow: {}",
            app.clock.fade
        );

        let mut app = move_clock_app_with_mode("hide-pointer-elsewhere", OverflowMode::Hide);
        app.commit_move_cancel(1_880.0, InputSource::Pointer, Some((0.5, 0.5)));
        assert!(!app.row.is_move_mode());
        assert!(app.router.last_pointer.is_some());
        assert!(app.router.hover_target.is_none());
        assert!(!app.row.is_overflow_panel_open());
        assert!(!app.row.is_revealed());
        assert_overflow_clock_crossfades_and_stays(&mut app, 1_880, "hide pointer elsewhere");

        let mut app = move_clock_app_with_mode("hide-touch-cancel", OverflowMode::Hide);
        let (x, y) = point_for(&app, "overflow");
        send_touch(&mut app, TouchPhase::Down, x, y, 1_800);
        send_touch(&mut app, TouchPhase::Up, x, y, 1_840);
        send_touch(&mut app, TouchPhase::Down, x, y, 1_880);
        assert!(!app.row.is_move_mode(), "touch cancel exits move mode");
        assert_overflow_clock_crossfades_and_stays(&mut app, 1_880, "hide touch cancel");
        assert!(app.router.last_pointer.is_none());
        assert!(app.router.hover_target.is_none());

        let mut app = move_clock_app_with_mode("hide-touch-drag", OverflowMode::Hide);
        let (x, y) = point_for(&app, "overflow");
        let up = touch_drag_overflow(&mut app, x, y, 1_800);
        let snap_pos = app.row.move_snap_pos().expect("snap target").to_string();
        let fly_end = up + app.typed_config.timing.move_snap.ceil() as u64 + 5;
        app.tick_with_clock(fly_end, Some(DialTime::fixed(8, 9, 12)));
        assert!(app.row.is_move_mode());
        let press_at = fly_end + 10;
        send_touch(&mut app, TouchPhase::Down, x, y, press_at);
        send_touch(&mut app, TouchPhase::Up, x, y, press_at + 40);
        send_touch(&mut app, TouchPhase::Down, x, y, press_at + 80);
        assert!(!app.row.is_move_mode(), "touch drag-drop commit exits");
        assert_eq!(app.state.position(), app.row.geometry().position);
        assert_eq!(app.row.geometry().position, snap_pos);
        assert_overflow_clock_crossfades_and_stays(
            &mut app,
            press_at + 80,
            "hide touch drag-drop commit",
        );
        assert!(app.router.last_pointer.is_none());
        assert!(app.router.hover_target.is_none());
    }

    #[test]
    fn pointer_corner_trajectories_open_applets_repeatedly() {
        let mut app = volume_app("corner-trajectories");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.tick(1_000);
        let mut now = 1_100u64;
        for cycle in 0..3 {
            for name in ["wifi", "bluetooth"] {
                for corner in 0..4 {
                    let corner_pt = applet_corner(&app, name, corner);
                    send_pointer(&mut app, PointerKind::Enter, corner_pt.0, corner_pt.1, now);
                    if cycle == 0 && corner == 2 {
                        send_pointer(
                            &mut app,
                            PointerKind::Press(PRIMARY_POINTER_BUTTON),
                            corner_pt.0,
                            corner_pt.1,
                            now + 2,
                        );
                        send_pointer(
                            &mut app,
                            PointerKind::Release(PRIMARY_POINTER_BUTTON),
                            corner_pt.0,
                            corner_pt.1,
                            now + 4,
                        );
                        assert_eq!(
                            app.panel_hub.current(),
                            None,
                            "corner press must stay a no-op"
                        );
                    }
                    let center = point_for(&app, name);
                    send_pointer(&mut app, PointerKind::Motion, center.0, center.1, now + 8);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some(name),
                        "cycle {cycle} {name} corner {corner} did not open"
                    );
                    assert!(app.row.entry(name).unwrap().panel_open);
                    now += 20;
                    now = settle_panel_closed(&mut app, name, now);
                }
            }
            let corner = applet_corner(&app, "wifi", 3);
            let (bx, by) = point_for(&app, "bluetooth");
            send_pointer(&mut app, PointerKind::Enter, corner.0, corner.1, now);
            send_pointer(&mut app, PointerKind::Motion, bx, by, now + 8);
            assert_eq!(
                app.panel_hub.current(),
                Some("bluetooth"),
                "cycle {cycle}: corner to neighboring disc did not open"
            );
            now += 20;
            now = settle_panel_closed(&mut app, "bluetooth", now);
        }
    }

    #[test]
    fn hover_motion_reopens_after_menu_close_cycles() {
        let mut app = volume_app("menu-close-hover");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.tick(1_000);
        let mut now = 1_100u64;
        for cycle in 0..3 {
            pointer_enter(&mut app, "wifi", now);
            app.tick(now + 300);
            now += 320;
            assert_eq!(app.panel_hub.current(), Some("wifi"));
            app.run_step_action("wifi", 3, now);
            assert!(app.menus.open.is_some());
            now += 20;
            app.close_menu(now);
            assert!(app.menus.open.is_none());
            assert!(app.live.panel.closing);
            let center = point_for(&app, "wifi");
            send_pointer(&mut app, PointerKind::Motion, center.0, center.1, now + 8);
            assert_eq!(
                app.panel_hub.current(),
                Some("wifi"),
                "cycle {cycle}: menu close motion did not reopen wifi"
            );
            assert!(
                !app.live.panel.closing,
                "cycle {cycle}: menu close was not cancelled"
            );
            app.tick(now + 350);
            assert_eq!(app.panel_hub.current(), Some("wifi"));
            now += 360;
            now = settle_panel_closed(&mut app, "wifi", now);
        }
    }

    #[test]
    fn hover_corner_entry_reopens_through_closing_timings() {
        for delay in [0u64, 150, 280, 340] {
            let mut app = volume_app(&format!("panel-close-timing-{delay}"));
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position("bottom-middle");
            app.sync_model_visibility();
            app.tick(1_000);
            let mut now = 1_100u64;
            for cycle in 0..2 {
                pointer_enter(&mut app, "wifi", now);
                app.tick(now + 300);
                now += 320;
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                let close_start = now;
                app.begin_close_open_panel(close_start as f64);
                assert!(app.live.panel.closing);
                pointer_leave(&mut app, close_start);
                if delay < 300 {
                    let t = close_start + delay;
                    enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "panel close delay {delay} cycle {cycle}"
                    );
                    assert!(
                        !app.live.panel.closing,
                        "close not cancelled at delay {delay}"
                    );
                    assert!(app.row.entry("wifi").unwrap().panel_open);
                    app.tick(t + 350);
                    assert_eq!(app.panel_hub.current(), Some("wifi"));
                    now = t + 360;
                } else {
                    app.tick(close_start + 320);
                    assert_eq!(app.panel_hub.current(), None);
                    assert!(!app.row.entry("wifi").unwrap().panel_open);
                    let t = close_start + 330;
                    enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "just-after panel close delay {delay} cycle {cycle}"
                    );
                    app.tick(t + 350);
                    assert_eq!(app.panel_hub.current(), Some("wifi"));
                    now = t + 360;
                }
                now = settle_panel_closed(&mut app, "wifi", now);
            }
        }

        for delay in [0u64, 110, 210, 540] {
            let mut app = volume_app(&format!("leave-grace-timing-{delay}"));
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position("bottom-middle");
            app.sync_model_visibility();
            app.tick(1_000);
            let mut now = 1_100u64;
            for cycle in 0..2 {
                pointer_enter(&mut app, "wifi", now);
                app.tick(now + 300);
                now += 320;
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                let leave_at = now;
                pointer_leave(&mut app, leave_at);
                if delay < 220 {
                    let t = leave_at + delay;
                    enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "leave grace delay {delay} cycle {cycle}"
                    );
                    assert!(!app.live.panel.closing);
                    app.tick(leave_at + 220 + 300 + 50);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "leave grace cancel did not stick at delay {delay}"
                    );
                    now = leave_at + 900;
                } else {
                    app.tick(leave_at + 220);
                    app.tick(leave_at + 220 + 300 + 20);
                    assert_eq!(app.panel_hub.current(), None);
                    let t = leave_at + 540;
                    enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "just-after leave close delay {delay} cycle {cycle}"
                    );
                    app.tick(t + 350);
                    assert_eq!(app.panel_hub.current(), Some("wifi"));
                    now = t + 360;
                }
                now = settle_panel_closed(&mut app, "wifi", now);
            }
        }

        for delay in [0u64, 150, 280, 340] {
            let mut app = volume_app(&format!("panel-switch-timing-{delay}"));
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position("bottom-middle");
            app.sync_model_visibility();
            app.tick(1_000);
            let mut now = 1_100u64;
            for cycle in 0..2 {
                pointer_enter(&mut app, "wifi", now);
                app.tick(now + 300);
                now += 320;
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                let switch_at = now;
                app.open_panel_from_route(
                    "bluetooth",
                    PanelOrigin::Pointer,
                    switch_at as f64,
                    false,
                );
                assert_eq!(app.panel_hub.current(), Some("bluetooth"));
                assert!(app.live.is_closing("wifi"));
                pointer_leave(&mut app, switch_at);
                if delay < 300 {
                    let t = switch_at + delay;
                    enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "panel switch delay {delay} cycle {cycle}"
                    );
                    assert!(
                        !app.live.is_closing("wifi"),
                        "switched-away panel close not cancelled at delay {delay}"
                    );
                    app.tick(t + 350);
                    assert_eq!(app.panel_hub.current(), Some("wifi"));
                    now = t + 360;
                } else {
                    app.tick(switch_at + 320);
                    assert_eq!(app.panel_hub.current(), Some("bluetooth"));
                    assert!(!app.live.is_closing("wifi"));
                    let t = switch_at + 340;
                    enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                    assert_eq!(
                        app.panel_hub.current(),
                        Some("wifi"),
                        "just-after panel switch delay {delay} cycle {cycle}"
                    );
                    app.tick(t + 350);
                    assert_eq!(app.panel_hub.current(), Some("wifi"));
                    now = t + 360;
                }
                now = settle_panel_closed(&mut app, "wifi", now);
            }
        }
    }

    #[test]
    fn hover_corner_entry_reopens_overflow_through_collapse_and_move_exit() {
        for delay in [0u64, 300, 580, 620] {
            let mut app = overflow_dock_app(
                &format!("overflow-collapse-timing-{delay}"),
                "bottom-middle",
                OverflowMode::Auto,
            );
            app.typed_config.timing.overflow_idle = 50.0;
            app.row.sync_config(app.typed_config.clone());
            pointer_enter(&mut app, "overflow", 1_100);
            app.tick(1_400);
            assert!(app.row.is_overflow_panel_open());
            assert!(app.row.is_revealed());
            pointer_leave(&mut app, 1_500);
            app.tick(1_720);
            app.tick(2_060);
            assert!(!app.row.is_overflow_panel_open());
            let collapse_at = 2_140;
            app.tick(collapse_at);
            assert!(
                app.row.is_revealing(),
                "delay {delay}: collapse did not start"
            );
            assert!(!app.row.is_revealed());
            if delay < 600 {
                let t = collapse_at + delay;
                enter_from_corner_into_disc(&mut app, "overflow", 0, t);
                assert!(
                    app.row.is_overflow_panel_open(),
                    "overflow collapse delay {delay}: panel did not reopen"
                );
                assert!(
                    app.row.is_revealed(),
                    "overflow collapse delay {delay}: reveal did not reopen"
                );
                assert!(app.live.panel_open("overflow"));
                app.tick(t + 500);
                assert!(app.row.is_overflow_panel_open());
                assert!(app.row.is_revealed());
            } else {
                app.tick(collapse_at + 620);
                assert!(!app.row.is_revealing());
                assert!(!app.row.is_revealed());
                let t = collapse_at + 640;
                enter_from_corner_into_disc(&mut app, "overflow", 0, t);
                assert!(
                    app.row.is_overflow_panel_open(),
                    "just-after overflow collapse did not reopen"
                );
                assert!(app.row.is_revealed());
                app.tick(t + 500);
                assert!(app.row.is_overflow_panel_open());
                assert!(app.row.is_revealed());
            }
        }

        let mut app = move_clock_app_with_mode("move-corner-reopen", OverflowMode::Hide);
        let corner = applet_corner(&app, "overflow", 0);
        app.commit_move_cancel(1_880.0, InputSource::Pointer, Some(corner));
        assert!(!app.row.is_move_mode());
        assert!(app.router.last_pointer.is_some());
        assert!(app.router.hover_target.is_none());
        assert!(!app.row.is_overflow_panel_open());
        assert!(app.clock.fade < 0.01);
        let center = point_for(&app, "overflow");
        send_pointer(&mut app, PointerKind::Motion, center.0, center.1, 1_900);
        assert!(
            app.row.is_overflow_panel_open(),
            "motion from move-exit corner into overflow disc did not open"
        );
        assert!(app.row.is_revealed());
        assert_eq!(app.router.last_pointer, Some(center));
        assert_eq!(app.router.hover_target.as_deref(), Some("overflow"));
    }

    #[test]
    fn move_mode_cancel_and_completion_rearm_the_clock_timeline() {
        let mut app = app("move-clock-rearm");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(crate::state::OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
        assert!(app.clock.fade > 0.999);
        app.run_step_action("overflow", 3, 1_000);
        assert!(app.row.is_move_mode());
        app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
        app.tick_with_clock(1_700, Some(DialTime::fixed(8, 9, 11)));
        assert!(app.clock.fade <= 0.001);

        app.commit_move_cancel(1_880.0, InputSource::Pointer, Some((0.5, 0.5)));
        assert!(!app.row.is_move_mode());
        assert!(app.router.last_pointer.is_some());
        assert!(app.clock.fade < 0.01);
        assert!(app.next_deadline_ms().is_some());
        app.tick(1_897);
        assert!(app.clock.fade > 0.0 && app.clock.fade < 1.0);
        app.tick(1_880 + app.typed_config.timing.pill_anim.ceil() as u64 + 2);
        assert!(app.clock.fade > 0.999, "pointer cancel fades clock in");
        assert!(!app.clock_timeline.reappear_pending());
        assert_eq!(overflow_clock_fade(&app), 1.0);
        let next = app.next_deadline_ms().expect("clock deadline after cancel");
        assert!(next > 1_880);

        app.run_step_action("overflow", 3, 5_000);
        app.tick_with_clock(5_000, Some(DialTime::fixed(8, 9, 15)));
        app.tick_with_clock(5_800, Some(DialTime::fixed(8, 9, 16)));
        assert!(app.row.is_move_mode());
        assert!(app.clock.fade <= 0.001);
        let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
        let completion = 5_000 + timeout + 1;
        app.tick_with_clock(completion, Some(DialTime::fixed(8, 9, 20)));
        assert!(!app.row.is_move_mode());
        assert!(
            app.clock.fade > 0.999,
            "timeout shows the clock immediately"
        );
        assert!(!app.clock_timeline.reappear_pending());
        assert_eq!(overflow_clock_fade(&app), 1.0);
        assert!(app.next_deadline_ms().is_some());
    }

    #[test]
    fn wall_dial_time_applies_the_system_offset() {
        let seconds = 1_767_268_800; // 2026-01-01 12:00:00 UTC
        let offset = i64::from(tinshell_app::localtime::local_offset_seconds(seconds));
        assert_eq!(
            wall_dial_time_at(seconds),
            DialTime::from_local_epoch(seconds, offset)
        );
    }

    #[test]
    fn clock_text_layers_follow_time_changes_while_second_hand_moves() {
        let mut app = app("clock-frozen-text");
        app.tick_with_clock(0, Some(DialTime::fixed(8, 9, 10)));
        let layers = app.clock.text_layers.as_ref().expect("clock text layers");
        assert_eq!(layers[0].lines, vec!["08", "09"]);
        app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 11)));
        let layers = app.clock.text_layers.as_ref().expect("clock text layers");
        assert_eq!(layers[0].lines, vec!["08", "09"]);
        assert_eq!(app.clock.time.second, 11);
        app.tick_with_clock(60_000, Some(DialTime::fixed(8, 10, 0)));
        let layers = app.clock.text_layers.as_ref().expect("clock text layers");
        assert_eq!(layers[0].lines, vec!["08", "10"]);
        assert_eq!(app.clock.time.hh, "08");
        assert_eq!(app.clock.time.mm, "10");
        assert_eq!(
            layers.len(),
            1,
            "time digit changes adopt without a cross-fade"
        );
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
        let deadline = app.next_deadline_ms().expect("fade deadline");
        assert!(deadline <= 1200 && deadline > 1000, "unexpected {deadline}");
        app.tick_with_clock(1200, Some(DialTime::fixed(8, 9, 11)));
        assert_eq!(app.opacity(1200.0), 0.0);
    }

    fn volume_app(name: &str) -> DockApp {
        let mut app = app(name);
        app.backend = tinshell_applets::Backend::empty();
        app.apply_overflow_mode(OverflowMode::Show);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app
    }

    fn set_volume(app: &mut DockApp, volume: f64, muted: bool, kind: SpeakerKind, now_ms: f64) {
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume,
                muted,
                kind,
            },
            now_ms,
        );
    }

    fn pointer_enter(app: &mut DockApp, name: &str, now_ms: u64) {
        let (x, y) = point_for(app, name);
        let entered_ms = now_ms.saturating_sub(crate::input::ENTER_OPEN_DELAY_MS as u64);
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            entered_ms,
        );
        app.tick(now_ms);
    }

    fn pointer_leave(app: &mut DockApp, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Leave,
                source: RuntimeInputSource::Pointer,
                x: 0.0,
                y: 0.0,
                modifiers: Default::default(),
                serial: None,
            },
            now_ms,
        );
    }

    fn applet_corner(app: &DockApp, name: &str, corner: usize) -> (f64, f64) {
        let (cx, cy) = point_for(app, name);
        let offset = app.typed_config.layout.icon_size / 2.0 - 2.0;
        let sx = if corner.is_multiple_of(2) { -1.0 } else { 1.0 };
        let sy = if corner < 2 { -1.0 } else { 1.0 };
        (cx + sx * offset, cy + sy * offset)
    }

    fn enter_from_corner_into_disc(app: &mut DockApp, name: &str, corner: usize, now_ms: u64) {
        let corner_pt = applet_corner(app, name, corner);
        let center = point_for(app, name);
        send_pointer(app, PointerKind::Enter, corner_pt.0, corner_pt.1, now_ms);
        send_pointer(app, PointerKind::Motion, center.0, center.1, now_ms + 8);
    }

    fn settle_panel_closed(app: &mut DockApp, name: &str, mut now: u64) -> u64 {
        pointer_leave(app, now);
        let grace = app.typed_config.timing.leave_grace.ceil() as u64;
        let anim = app.typed_config.timing.pill_anim.ceil() as u64;
        app.tick(now + grace);
        now += grace;
        app.tick(now + anim + 20);
        now += anim + 20;
        assert_eq!(app.panel_hub.current(), None, "{name} panel did not close");
        assert!(!app.row.entry(name).unwrap().panel_open);
        now + 30
    }

    fn open_settled_volume(app: &mut DockApp, volume: f64, kind: SpeakerKind, now_ms: u64) {
        set_volume(app, volume, false, kind, now_ms as f64);
        pointer_enter(app, "volume", now_ms);
        app.tick(now_ms + 150);
        app.tick(now_ms + 300);
        assert_eq!(app.live.panel.growth, 1.0);
        assert_eq!(app.panel_hub.current(), Some("volume"));
    }

    #[test]
    fn hover_enter_opens_volume_immediately_and_grows_linearly() {
        let mut app = volume_app("hover-open");
        set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
        pointer_enter(&mut app, "volume", 1000);
        assert_eq!(app.panel_hub.current(), Some("volume"));
        assert!(app.row.entry("volume").unwrap().panel_open);
        assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
        assert_eq!(app.live.panel.growth, 0.0);
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 34.0);
        let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert_eq!(sample.growth, 0.0);
        assert!((sample.ring_fill - 1.0).abs() < 1e-9);
        assert!(
            app.next_deadline_ms()
                .is_some_and(|deadline| deadline <= 1017)
        );

        app.tick(1150);
        assert!((app.live.panel.growth - 0.5).abs() < 1e-9);
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 87.0);
        let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert!((sample.value - 100.0).abs() < 1e-9);
        assert!((sample.ring_fill - 0.5).abs() < 0.002);

        app.tick(1300);
        assert_eq!(app.live.panel.growth, 1.0);
        assert!(!app.live.panel.is_animating());
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 140.0);
        let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert!(sample.ring_fill < 0.002);
    }

    #[test]
    fn hover_leave_waits_grace_and_closes_with_cubic_ease_in() {
        let mut app = volume_app("leave-close");
        open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
        pointer_leave(&mut app, 2000);
        assert_eq!(app.live.panel.leave_deadline_ms, Some(2220.0));
        assert!(!app.live.panel.closing);
        app.tick(2219);
        assert!(app.panel_hub.is_open());
        assert!(!app.live.panel.closing);

        app.tick(2220);
        assert!(app.live.panel.closing);
        assert_eq!(app.live.panel.growth, 1.0);
        app.tick(2370);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 127.0);
        let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert!((sample.ring_fill - (1.0 - 93.0 / 106.0)).abs() < 0.01);

        app.tick(2520);
        assert!(!app.live.panel.closing);
        assert_eq!(app.live.panel.name, None);
        assert!(!app.panel_hub.is_open());
        assert!(!app.row.entry("volume").unwrap().panel_open);
        assert!(!app.live.is_closing("volume"));
    }

    #[test]
    fn reentry_during_grace_and_mid_close_cancels_close_and_reopens() {
        let mut app = volume_app("reentry");
        open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
        pointer_leave(&mut app, 2000);
        assert_eq!(app.live.panel.leave_deadline_ms, Some(2220.0));
        app.tick(2100);
        pointer_enter(&mut app, "volume", 2100);
        assert_eq!(app.live.panel.leave_deadline_ms, None);
        assert!(!app.live.panel.closing);
        assert_eq!(app.live.panel.growth, 1.0);

        pointer_leave(&mut app, 2200);
        app.tick(2420);
        assert!(app.live.panel.closing);
        app.tick(2570);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        pointer_enter(&mut app, "volume", 2570);
        assert_eq!(app.panel_hub.current(), Some("volume"));
        assert!(!app.live.panel.closing);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        app.tick(2589);
        let mid = app.live.panel.growth;
        assert!(mid > 0.875 && mid < 1.0);
        app.tick(2610);
        assert_eq!(app.live.panel.growth, 1.0);
        assert!(!app.live.panel.is_animating());
    }

    #[test]
    fn element_fade_crossfades_ring_and_glyph_over_180ms_ease_out() {
        let mut app = volume_app("fade");
        open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
        set_volume(&mut app, 100.0, true, SpeakerKind::Usb, 4000.0);
        let applet = app.live.applet("volume").unwrap();
        assert!(applet.ring_fade.is_animating());
        assert!(applet.glyph_fade.is_animating());
        assert_eq!(applet.ring_fade.progress(), 0.0);
        let layers = applet.ring_fade.layers();
        assert_eq!(layers.len(), 2);
        assert!((layers[0].1 - 1.0).abs() < 1e-9);
        assert!((layers[1].1 - 0.0).abs() < 1e-9);

        app.tick(4090);
        let applet = app.live.applet("volume").unwrap();
        let progress = applet.ring_fade.progress();
        assert!((progress - 0.875).abs() < 1e-9);
        let layers = applet.ring_fade.layers();
        assert!((layers[0].1 - 0.125).abs() < 1e-9);
        assert!((layers[1].1 - 0.875).abs() < 1e-9);
        let glyph_layers = applet.glyph_fade.layers();
        assert_eq!(glyph_layers[1].0, "\u{eee8}");
        assert!((glyph_layers[1].1 - 0.875).abs() < 1e-9);

        app.tick(4180);
        let applet = app.live.applet("volume").unwrap();
        assert!(!applet.ring_fade.is_animating());
        assert!(!applet.glyph_fade.is_animating());
        assert_eq!(applet.ring_fade.layers().len(), 1);
        assert_eq!(applet.glyph_fade.layers().len(), 1);
    }

    #[test]
    fn closed_value_change_steps_thirty_percent_per_frame_at_framerate() {
        let mut app = volume_app("eased");
        set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
        app.tick(5000);
        assert_eq!(app.live.applet("volume").unwrap().eased.value(), 100.0);
        set_volume(&mut app, 40.0, false, SpeakerKind::Speaker, 5000.0);
        assert_eq!(app.live.applet("volume").unwrap().eased.value(), 100.0);
        app.tick(5016);
        assert_eq!(app.live.applet("volume").unwrap().eased.value(), 100.0);
        app.tick(5017);
        assert!((app.live.applet("volume").unwrap().eased.value() - 82.0).abs() < 1e-6);
        app.tick(5034);
        assert!((app.live.applet("volume").unwrap().eased.value() - 69.4).abs() < 1e-6);
        let mut now = 5034;
        while app.live.applet("volume").unwrap().eased.moving() && now < 6000 {
            now += 17;
            app.tick(now);
        }
        assert_eq!(app.live.applet("volume").unwrap().eased.value(), 40.0);
        assert!(!app.live.applet("volume").unwrap().eased.behind(40.0));
    }

    #[test]
    fn external_change_glides_slider_over_200ms_quad_in_out() {
        let mut app = volume_app("external");
        open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
        set_volume(&mut app, 40.0, false, SpeakerKind::Speaker, 4000.0);
        assert_eq!(app.live.applet("volume").unwrap().display, 100.0);
        app.tick(4050);
        let display = app.live.applet("volume").unwrap().display;
        assert!((display - 92.5).abs() < 1e-6);
        app.tick(4100);
        let display = app.live.applet("volume").unwrap().display;
        assert!((display - 70.0).abs() < 1e-6);
        app.tick(4200);
        let applet = app.live.applet("volume").unwrap();
        assert_eq!(applet.display, 40.0);
        assert_eq!(applet.target, 40.0);
    }

    #[test]
    fn touch_press_opens_volume_and_ignores_pointer_leave() {
        let mut app = volume_app("touch");
        set_volume(&mut app, 72.0, false, SpeakerKind::Speaker, 0.0);
        let (x, y) = point_for(&app, "volume");
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Down,
                id: 1,
                x,
                y,
            },
            1000,
        );
        assert_eq!(app.panel_hub.current(), Some("volume"));
        assert_eq!(app.panel_hub.origin(), Some(PanelOrigin::Touch));
        assert_eq!(app.live.panel.origin, PanelOrigin::Touch);
        assert_eq!(app.panel_auto_close.timer_delay_ms(), Some(5000.0));
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Up,
                id: 1,
                x,
                y,
            },
            1_010,
        );
        app.tick(1100);
        assert!((app.live.panel.growth - 100.0 / 300.0).abs() < 0.01);
        pointer_leave(&mut app, 1150);
        assert_eq!(app.live.panel.leave_deadline_ms, None);
        assert!(!app.live.panel.closing);
        assert_eq!(app.panel_hub.current(), Some("volume"));
    }

    #[test]
    fn mount_populates_live_volume_and_brightness_samples() {
        let app = volume_app("live-samples");
        assert!(app.live.applet("volume").is_some());
        assert!(app.live.applet("brightness").is_some());
        for key in ["volume", "brightness"] {
            let sample = app.samples.get(key).expect("live sample");
            assert!(sample.live.is_some(), "{key} sample needs live data");
        }
        let snapshot = app.live_snapshot_all();
        assert!(snapshot.contains("volume reading="));
        assert!(snapshot.contains("brightness reading="));
    }

    #[test]
    fn backend_poll_updates_apply_volume_events_to_live_state() {
        use serde_json::Value;
        use tinshell_applets::{Domain, DomainEvent};
        use tinshell_ipc::applets::AppletError;

        struct VolumeEventDomain {
            events: Vec<DomainEvent>,
        }
        impl Domain for VolumeEventDomain {
            fn name(&self) -> &'static str {
                "volume"
            }
            fn members(&self) -> &'static [&'static str] {
                &["volumeState"]
            }
            fn call(&mut self, _member: &str, _args: &[Value]) -> Result<Value, AppletError> {
                Ok(Value::Null)
            }
            fn take_events(&mut self) -> Vec<DomainEvent> {
                std::mem::take(&mut self.events)
            }
        }

        let mut app = volume_app("poll-updates");
        app.backend.register_domain(Box::new(VolumeEventDomain {
            events: vec![DomainEvent::new(
                "volumeState",
                serde_json::json!({
                    "available": true,
                    "volume": 55,
                    "muted": true,
                    "kind": "headset"
                }),
            )],
        }));
        app.tick(500);
        let applet = app.live.applet("volume").unwrap();
        assert_eq!(applet.reading, 55.0);
        assert!(applet.muted);
        assert!(applet.available);
        assert_eq!(applet.kind, "headset");
        assert_eq!(applet.target, 55.0);
        let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert!(sample.muted);
        assert_live_value_after_frames(&mut app);
    }

    fn assert_live_value_after_frames(app: &mut DockApp) {
        let mut now = 500;
        for _ in 0..60 {
            now += 17;
            app.tick(now);
        }
        let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert_eq!(app.live.applet("volume").unwrap().eased.value(), 55.0);
        assert!((sample.value - 55.0).abs() < 1e-9);
    }

    #[test]
    fn brightness_screen_update_reaches_live_sample() {
        let mut app = volume_app("brightness-live");
        app.apply_brightness_screen(44.0, 1000.0);
        assert_eq!(app.live.applet("brightness").unwrap().reading, 44.0);
        let mut now = 1000;
        for _ in 0..80 {
            now += 17;
            app.tick(now);
        }
        let sample = app.samples.get("brightness").unwrap().live.clone().unwrap();
        assert!((sample.value - 44.0).abs() < 1e-9);
    }

    struct LiveFakeDomain {
        name: &'static str,
        calls: std::sync::Arc<std::sync::Mutex<Vec<(String, String, serde_json::Value)>>>,
    }

    impl tinshell_applets::domains::Domain for LiveFakeDomain {
        fn name(&self) -> &'static str {
            self.name
        }

        fn members(&self) -> &'static [&'static str] {
            match self.name {
                "workspaces" => &["fetchWorkspaceState", "jumpToWorkspace"],
                "battery" => &[
                    "batteryState",
                    "chargeThresholdStore.get",
                    "chargeThresholdStore.set",
                    "pluggedSinceStore.get",
                    "pluggedSinceStore.set",
                ],
                "fs" => &["readFileAsync", "writeFileAsync"],
                "tlp" => &["tlpProfile", "tlpProfileColour"],
                "wifi" => &["wifiStatus", "setWifiEnabled", "rescanWifi"],
                "network" => &["netState"],
                "bluetooth" => &[
                    "bluetoothStatus",
                    "adapterDiscovering",
                    "adapterExists",
                    "setBluetoothEnabled",
                    "bluetoothEnabledStore.get",
                    "bluetoothEnabledStore.set",
                    "startDiscovery",
                    "stopDiscovery",
                ],
                "mpris" => &["mprisState", "playPause", "next", "previous"],
                "power-profile" => &[
                    "readProfile",
                    "profileStore.get",
                    "profileStore.set",
                    "writeProfile",
                ],
                "system" => &["systemTick", "gpuColour", "systemUptime"],
                "cpu" => &["cpuUtilization", "ramUtilization", "cpuTemperature"],
                "tablet" => &["tabletInfo"],
                "power" => &["isInhibitActive"],
                "screengrab" => &["isRecording"],
                _ => &[],
            }
        }

        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            use serde_json::json;
            let arg = args.first().cloned().unwrap_or(serde_json::Value::Null);
            self.calls.lock().unwrap().push((
                self.name.to_string(),
                member.to_string(),
                arg.clone(),
            ));
            match (self.name, member) {
                ("workspaces", "fetchWorkspaceState") => Ok(json!({"event":[{"active":3}]})),
                ("workspaces", "jumpToWorkspace") => Ok(serde_json::Value::Null),
                ("battery", "batteryState") => Ok(json!({
                    "percentage": 55,
                    "wattage": 12.5,
                    "status": "Discharging"
                })),
                ("battery", "chargeThresholdStore.get") => Ok(serde_json::Value::Null),
                ("battery", "chargeThresholdStore.set") => Ok(json!(true)),
                ("battery", "pluggedSinceStore.get") => Ok(json!(0)),
                ("battery", "pluggedSinceStore.set") => Ok(json!(true)),
                ("fs", "readFileAsync") => Ok(json!("80")),
                ("fs", "writeFileAsync") => Ok(json!(true)),
                ("tlp", "tlpProfile") => Ok(json!("balanced")),
                ("tlp", "tlpProfileColour") => Ok(json!("none")),
                ("wifi", "wifiStatus") => Ok(json!({
                    "enabled": true,
                    "connected": true,
                    "signal": 80,
                    "connectivity": "full"
                })),
                ("wifi", "setWifiEnabled") => Ok(json!({"ok": true})),
                ("wifi", "rescanWifi") => Ok(json!({"ok": true})),
                ("network", "netState") => Ok(json!({
                    "down": 10, "up": 5, "downRing": 60, "upRing": 10
                })),
                ("bluetooth", "bluetoothStatus") => Ok(json!({
                    "enabled": true, "connected": false
                })),
                ("bluetooth", "adapterDiscovering") => Ok(json!(false)),
                ("bluetooth", "adapterExists") => Ok(json!(false)),
                ("mpris", "mprisState") => Ok(json!({"event":[{
                    "playing": true,
                    "noPlayer": false,
                    "positionUs": 1000000,
                    "lengthUs": 4000000,
                    "player": "spotify",
                    "title": "track",
                    "artist": "artist",
                    "sampledAtUs": 1000
                }]})),
                ("power-profile", "readProfile") => Ok(json!("balanced")),
                ("power-profile", "profileStore.get") => Ok(json!(false)),
                ("power-profile", "profileStore.set") => Ok(json!(true)),
                ("power-profile", "writeProfile") => Ok(json!(true)),
                ("system", "systemTick") => Ok(json!({"gpuStatus": "unknown"})),
                ("system", "gpuColour") => Ok(json!("none")),
                ("system", "systemUptime") => Ok(json!(3600)),
                ("cpu", "cpuUtilization") => Ok(json!(35.0)),
                ("cpu", "ramUtilization") => Ok(json!(60.0)),
                ("cpu", "cpuTemperature") => Ok(json!(52.0)),
                ("tablet", "tabletInfo") => Ok(json!("override=auto switch=1 tablet=yes")),
                ("power", "isInhibitActive") => Ok(json!(false)),
                ("screengrab", "isRecording") => Ok(json!(false)),
                _ => Ok(serde_json::Value::Null),
            }
        }
    }

    #[test]
    fn live_dock_models_follow_backend_samples_and_panel_selection() {
        use tinshell_applets::Backend;
        let mut app = app("live-models");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut backend = Backend::empty();
        for name in [
            "workspaces",
            "battery",
            "fs",
            "tlp",
            "wifi",
            "network",
            "bluetooth",
            "mpris",
            "power-profile",
            "system",
            "cpu",
            "tablet",
            "power",
            "screengrab",
        ] {
            backend.register_domain(Box::new(LiveFakeDomain {
                name,
                calls: calls.clone(),
            }));
        }
        app.backend = backend;
        app.apply_overflow_mode(OverflowMode::Show);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.refresh_all_models(1_000);
        app.sync_model_visibility();
        app.refresh_live_samples();

        assert_eq!(app.models.battery.percentage, 55.0);
        assert_eq!(app.models.battery.cap, Some(80.0));
        assert!(app.models.battery.cap_verified);
        assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
        assert!(!app.models.wifi.hidden);
        assert_eq!(app.models.bluetooth.glyph_name(), "bluetoothIdle");
        assert!(!app.models.bluetooth.hidden);
        assert!(app.models.media.playing);
        assert!((app.models.media.progress(1_000.0) - 0.25).abs() < 0.001);
        assert_eq!(app.models.workspaces.active, 3);
        assert!(app.models.tablet);

        for key in [
            "battery",
            "workspaces",
            "performance",
            "media",
            "wifi",
            "bluetooth",
            "screengrab",
            "power",
            "keyboard",
            "lockSession",
            "overflow",
        ] {
            let sample = app
                .samples
                .get(key)
                .unwrap_or_else(|| panic!("live sample missing for {key}"));
            assert!(sample.visual.is_some(), "{key} needs live visual");
        }

        // Workspaces panel: click selects a workspace and commits on release.
        let ws_point = applet_point(&app, "workspaces");
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x: ws_point.0,
                y: ws_point.1,
                modifiers: Default::default(),
                serial: None,
            },
            2_000,
        );
        app.tick_with_clock(2_060, Some(DialTime::fixed(8, 0, 0)));
        app.tick_with_clock(2_300, Some(DialTime::fixed(8, 0, 0)));
        let geometry = app.row.geometry().clone();
        let config = app.typed_config.clone();
        let slot = app.row.entry("workspaces").unwrap().slot - app.router.band_start;
        let ws7_y = crate::panels::value_to_icon_centre_y(&config, &geometry, 60.0, 0.0, 100.0);
        let ws7_x = slot + config.layout.icon_size / 2.0;
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x: ws7_x,
                y: ws7_y,
                modifiers: Default::default(),
                serial: None,
            },
            2_400,
        );
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Release(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x: ws7_x,
                y: ws7_y,
                modifiers: Default::default(),
                serial: None,
            },
            2_450,
        );
        let workspace_calls: Vec<_> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(domain, member, _)| domain == "workspaces" && member == "jumpToWorkspace")
            .cloned()
            .collect();
        assert_eq!(workspace_calls.len(), 1);
        assert_eq!(workspace_calls[0].2, serde_json::json!(7));
        assert_eq!(app.models.workspaces.active, 7);
    }

    fn rendered_alpha_sum(surface: &mut ImageSurface) -> u64 {
        let data = surface.data().unwrap();
        data.chunks_exact(4).map(|px| u64::from(px[3])).sum()
    }

    #[test]
    fn menu_window_renders_live_content_for_each_menu_kind() {
        let mut app = app("live-menu");
        for kind in [
            MenuKind::Wifi,
            MenuKind::Bluetooth,
            MenuKind::ScreengrabCapture,
            MenuKind::ScreengrabSettings,
        ] {
            app.menus.open = Some(kind);
            app.sync_open_menu_panel();
            let (width, height) = if kind == MenuKind::ScreengrabCapture {
                (142, 40)
            } else {
                menu_extent(&app)
            };
            let mut surface = app
                .render_window("menu", width.max(1), height.max(1), 1.0)
                .unwrap();
            assert!(
                rendered_alpha_sum(&mut surface) > 0,
                "{kind:?} menu painted nothing"
            );
            if kind == MenuKind::ScreengrabCapture {
                assert_eq!((surface.width(), surface.height()), (142, 40));
            }
        }
    }

    #[test]
    fn clock_dial_shows_transient_volume_readout_in_readout_mode() {
        let mut app = app("clock-dial");
        app.apply_overflow_mode(OverflowMode::Hide);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 50.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            1_000.0,
        );
        app.seed_clock_lanes();
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 40.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            2_000.0,
        );
        app.update_clock_readouts(2_000);
        assert_eq!(app.clock.readout.as_deref(), Some("40"));
        let (value, bands) = app.clock.notch.clone().expect("transient notch bands");
        assert!((value - 40.0).abs() < 0.001);
        assert_eq!(bands.len(), 1);
        let expiry = 2_000 + app.typed_config.appearance.clock.transient_hold_ms as u64 + 10;
        app.clock_timeline
            .advance(expiry as f64, false, &app.typed_config);
        app.update_clock_readouts(expiry);
        assert!(app.clock.readout.is_none());
        let (_, bands) = app.clock.notch.clone().expect("battery notch bands");
        assert!(!bands.is_empty());
    }

    fn applet_point(app: &DockApp, name: &str) -> (f64, f64) {
        let entry = app.row.entry(name).expect("applet entry");
        let icon = app.typed_config.layout.icon_size;
        let slot = entry.slot - app.router.band_start;
        let half = icon / 2.0;
        let geometry = app.row.geometry();
        match geometry.grow_axis {
            crate::layout::Axis::Y => (
                slot + half,
                if geometry.grow_dir < 0 {
                    app.typed_config.layout.pill_height - half
                } else {
                    half
                },
            ),
            crate::layout::Axis::X => (
                if geometry.grow_dir < 0 {
                    app.typed_config.layout.pill_height - half
                } else {
                    half
                },
                slot + half,
            ),
        }
    }

    #[test]
    fn service_hooks_open_hover_panel_and_cap_wait() {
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
                modifiers: Default::default(),
                serial: None,
            },
            0,
        );
        app.tick(60);
        assert_eq!(app.panel_hub.current(), Some("wifi"));
        let mut service = app.service().unwrap();
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        assert_eq!(service.state.panel_hub.current(), Some("wifi"));
        assert!(service.state.next_deadline_ms().is_some());
    }

    #[test]
    fn clock_notch_eases_same_source_steps_and_readout_digits_follow() {
        let mut app = app("clock-notch-ease");
        app.apply_overflow_mode(OverflowMode::Hide);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 50.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            1_000.0,
        );
        app.seed_clock_lanes();
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 40.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            2_000.0,
        );
        app.update_clock_readouts(2_000);
        let (first, _) = app.clock.notch.clone().expect("transient notch");
        assert!((first - 40.0).abs() < 0.001);
        assert_eq!(app.clock.readout.as_deref(), Some("40"));

        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 45.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            2_016.0,
        );
        app.update_clock_readouts(2_016);
        let (step, _) = app.clock.notch.clone().expect("eased transient notch");
        assert!(step > 40.0 && step < 45.0, "step value {step}");
        assert!(app.clock_smooth_active(2_016));
        let next = app.next_deadline_ms().expect("smooth deadline");
        assert!(next <= 2_016 + 17, "smooth frame deadline {next}");

        let mut last = step;
        let mut now = 2_016;
        for _ in 0..40 {
            now += 17;
            app.update_clock_readouts(now);
            let (value, _) = app.clock.notch.clone().expect("notch");
            assert!(value >= last - 1e-6 && value <= 45.0 + 1e-6);
            last = value;
        }
        assert!((last - 45.0).abs() < 0.001);
        assert_eq!(app.clock.readout.as_deref(), Some("45"));
    }

    #[test]
    fn clock_notch_eases_battery_charge_and_volume_swap_arms_device_colour() {
        let mut battery_app = app("clock-battery-ease");
        battery_app.apply_overflow_mode(OverflowMode::Hide);
        battery_app.models.battery.percentage = 100.0;
        battery_app.seed_clock_lanes();
        battery_app.update_clock_readouts(1_000);
        battery_app.update_clock_readouts(1_016);
        battery_app.models.battery.percentage = 60.0;
        battery_app.update_clock_readouts(1_032);
        let (value, _) = battery_app.clock.notch.clone().expect("battery notch");
        assert!(value > 60.0 && value < 100.0, "battery eased value {value}");

        let mut swap = app("clock-swap");
        swap.apply_overflow_mode(OverflowMode::Hide);
        swap.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 50.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            1_000.0,
        );
        swap.seed_clock_lanes();
        swap.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 30.0,
                muted: false,
                kind: SpeakerKind::Headset,
            },
            2_000.0,
        );
        swap.update_clock_readouts(2_000);
        assert_eq!(swap.clock.readout.as_deref(), Some("30"));
        let transient = swap
            .clock_lanes
            .transient
            .as_ref()
            .expect("device swap transient");
        let headset = swap
            .typed_config
            .appearance
            .ring_colours
            .volume_by_type
            .get("headset")
            .copied()
            .unwrap();
        assert_eq!(transient.colour, headset);
        let (_, bands) = swap.clock.notch.clone().expect("device swap notch");
        assert_eq!(bands.len(), 1);
        assert_eq!(bands[0].colour, headset);
    }

    #[test]
    fn keyboard_step_actions_call_keyboard_domain_when_enabled_and_tablet_active() {
        struct KeyboardDomain {
            calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        }
        impl tinshell_applets::domains::Domain for KeyboardDomain {
            fn name(&self) -> &'static str {
                "keyboard"
            }
            fn members(&self) -> &'static [&'static str] {
                &["showMode", "enabled", "setShowMode", "layout", "nextLayout"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                self.calls.lock().unwrap().push(member.to_string());
                match member {
                    "enabled" => Ok(serde_json::json!(true)),
                    "showMode" => Ok(serde_json::json!("hide")),
                    "nextLayout" => Ok(serde_json::json!("thumbs")),
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(KeyboardDomain {
            calls: calls.clone(),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        models.keyboard.tablet_active = true;
        let config = crate::config::DockConfig::default();
        let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
            std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
        let home = std::path::Path::new("/tmp");
        crate::applet_live::execute_step_action(
            &mut backend,
            &mut models,
            &config,
            "keyboard",
            1,
            100,
            &external,
            home,
        );
        assert_eq!(models.keyboard.show_mode, "show");
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|name| name == "setShowMode")
        );
        crate::applet_live::execute_step_action(
            &mut backend,
            &mut models,
            &config,
            "keyboard",
            3,
            100,
            &external,
            home,
        );
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|name| name == "nextLayout")
        );
    }

    struct MenuFake {
        name: &'static str,
        calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }

    impl tinshell_applets::domains::Domain for MenuFake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn members(&self) -> &'static [&'static str] {
            match self.name {
                "wifi" => &[
                    "wifiStatus",
                    "subscribeWifiStatus",
                    "scanWifiNetworks",
                    "savedSsidList",
                    "connectWifi",
                    "disconnectWifi",
                    "forgetWifiNetwork",
                    "rescanWifi",
                ],
                "network" => &["netState"],
                "bluetooth" => &[
                    "bluetoothStatus",
                    "subscribeBluetoothStatus",
                    "adapterDiscovering",
                    "adapterExists",
                    "isBluetoothEnabled",
                    "listBluetoothDevices",
                    "connectDevice",
                    "disconnectDevice",
                    "removeDevice",
                    "pairDevice",
                    "registerAgent",
                    "unregisterAgent",
                    "startDiscovery",
                    "stopDiscovery",
                ],
                "screengrab" => &[
                    "resolveGeometry",
                    "takeStill",
                    "startRecording",
                    "stopRecording",
                    "isRecording",
                ],
                _ => &["renderCapturePath"],
            }
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push(serde_json::json!({
                "domain": self.name,
                "member": member,
                "args": args,
            }));
            match (self.name, member) {
                ("wifi", "wifiStatus") => Ok(serde_json::json!({
                    "enabled": true, "connected": true, "signal": 80, "connectivity": "full"
                })),
                ("wifi", "scanWifiNetworks") => {
                    let mut networks = vec![serde_json::json!({
                        "ssid": "Home", "signal": 80, "security": "", "inUse": true
                    })];
                    for index in 0..9 {
                        networks.push(serde_json::json!({
                            "ssid": format!("Cafe{index}"),
                            "signal": 60 - index as i64,
                            "security": "wpa",
                            "inUse": false
                        }));
                    }
                    Ok(Value::Array(networks))
                }
                ("wifi", "savedSsidList") => Ok(serde_json::json!(["Home", "Cafe0"])),
                ("wifi", "connectWifi") => {
                    if args.get(1).and_then(Value::as_str).is_none() {
                        Ok(serde_json::json!({"ok": false, "error": "needs password"}))
                    } else {
                        Ok(serde_json::json!({"ok": true}))
                    }
                }
                ("wifi", "rescanWifi") | ("wifi", "disconnectWifi") => {
                    Ok(serde_json::json!({"ok": true}))
                }
                ("wifi", "forgetWifiNetwork") => Ok(serde_json::json!({"ok": true})),
                ("network", "netState") => Ok(serde_json::json!({"downRing": 60, "upRing": 10})),
                ("bluetooth", "bluetoothStatus") => Ok(serde_json::json!({
                    "enabled": true, "connected": false
                })),
                ("bluetooth", "adapterDiscovering") => Ok(serde_json::json!(false)),
                ("bluetooth", "adapterExists") => Ok(serde_json::json!(true)),
                ("bluetooth", "isBluetoothEnabled") => Ok(serde_json::json!(true)),
                ("bluetooth", "listBluetoothDevices") => Ok(serde_json::json!([])),
                ("bluetooth", "registerAgent") | ("bluetooth", "unregisterAgent") => {
                    Ok(serde_json::Value::Null)
                }
                ("bluetooth", "connectDevice") | ("bluetooth", "disconnectDevice") => {
                    Ok(serde_json::json!({"ok": true}))
                }
                ("bluetooth", "removeDevice") => Ok(serde_json::json!({"ok": true})),
                ("screengrab", "resolveGeometry") => {
                    let mode = args.first().and_then(Value::as_str).unwrap_or("");
                    if matches!(mode, "fullscreen" | "window" | "select") {
                        Ok(serde_json::json!("0,0 10x10"))
                    } else {
                        Ok(Value::Null)
                    }
                }
                ("screengrab", "takeStill") => Ok(serde_json::json!(true)),
                ("screengrab", "startRecording") | ("screengrab", "stopRecording") => {
                    Ok(Value::Null)
                }
                ("screengrab", "isRecording") => Ok(serde_json::json!(false)),
                ("screengrab-naming", "renderCapturePath") => {
                    Ok(serde_json::json!("/tmp/tinshell-menu-capture.png"))
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
    }

    fn fake_menu_backend(
        calls: &std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    ) -> tinshell_applets::Backend {
        let mut backend = tinshell_applets::Backend::empty();
        for name in [
            "wifi",
            "network",
            "bluetooth",
            "screengrab",
            "screengrab-naming",
        ] {
            backend.register_domain(Box::new(MenuFake {
                name,
                calls: calls.clone(),
            }));
        }
        backend
    }

    fn menu_row_point(app: &DockApp, row: usize) -> (f64, f64) {
        let model = app.live_menu_model().expect("menu model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        (
            panel.x + crate::menu::MENU_PAD + 40.0,
            panel.y
                + crate::menu::MENU_PAD
                + row as f64 * crate::menu::ROW_HEIGHT
                + crate::menu::ROW_HEIGHT / 2.0
                - app.menus.scroll,
        )
    }

    fn scroll_menu_to_row(app: &mut DockApp, row: usize) {
        let model = app.live_menu_model().expect("menu model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
        let content = model.rows.len() as f64 * crate::menu::ROW_HEIGHT;
        let max_scroll = (content - inner_h).max(0.0);
        let target = row as f64 * crate::menu::ROW_HEIGHT;
        app.menus.scroll = target.min(max_scroll);
        app.menus.panel_rect = Some(panel);
        let _ = clip_top;
    }

    fn menu_press(app: &mut DockApp, x: f64, y: f64, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            now_ms,
        );
    }

    fn menu_release(app: &mut DockApp, x: f64, y: f64, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Release(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            now_ms,
        );
    }

    fn menu_motion(app: &mut DockApp, x: f64, y: f64, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Motion,
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            now_ms,
        );
    }

    fn menu_leave(app: &mut DockApp, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Leave,
                source: RuntimeInputSource::Pointer,
                x: 0.0,
                y: 0.0,
                modifiers: Default::default(),
                serial: None,
            },
            now_ms,
        );
    }

    fn surface_bytes(mut surface: ImageSurface) -> Vec<u8> {
        surface.data().unwrap().to_vec()
    }

    fn menu_extent(app: &DockApp) -> (u32, u32) {
        let shell = crate::panels::MenuShellGeometry::for_config(&app.typed_config);
        (
            shell.shell_width.round() as u32,
            shell.shell_height.round() as u32,
        )
    }

    fn render_menu_frame(app: &mut DockApp, scale: f64) -> Vec<u8> {
        let (width, height) = menu_extent(app);
        surface_bytes(
            app.render_window("menu", width.max(1), height.max(1), scale)
                .unwrap(),
        )
    }

    fn long_wifi_menu_app(label: &str) -> DockApp {
        let mut app = app(label);
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::Wifi);
        app.models.wifi.menu_scan = false;
        app.models.wifi.scanning = false;
        app.models.wifi.scan_deadline_ms = None;
        app.models.refresh_wifi_menu(&mut app.backend);
        app.models.wifi.menu_scan = false;
        app.models.wifi.scanning = false;
        app.models.wifi.scan_deadline_ms = None;
        app.menus.panel_rect = None;
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        app.refresh_live_samples();
        app
    }

    fn settings_row(app: &DockApp, label: &str) -> usize {
        app.live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| {
                matches!(
                    &row.kind,
                    crate::menu::RowKind::Entry { label: row_label, .. }
                        if row_label == label
                )
            })
            .unwrap_or_else(|| panic!("settings row {label}"))
    }

    fn menu_row(app: &DockApp, text: &str) -> usize {
        app.live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| {
                matches!(
                    &row.kind,
                    crate::menu::RowKind::Menu { text: row_text, .. } if row_text == text
                )
            })
            .unwrap_or_else(|| panic!("menu row {text}"))
    }

    #[test]
    fn wifi_menu_row_click_opens_password_entry_and_submit_connects() {
        let mut app = app("wifi-menu-flow");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::Wifi);
        app.models.wifi.menu_scan = false;
        app.models.wifi.scanning = false;
        app.models.wifi.scan_deadline_ms = None;
        app.models.refresh_wifi_menu(&mut app.backend);
        app.models.wifi.menu_scan = false;
        app.models.wifi.scanning = false;
        app.models.wifi.scan_deadline_ms = None;
        app.menus.panel_rect = None;
        app.sync_open_menu_panel();
        let target = app
            .live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| matches!(&row.kind, crate::menu::RowKind::Menu { text, .. } if text == "Cafe0"))
            .expect("Cafe0 row");
        let (x, y) = menu_row_point(&app, target);
        app.register_window(WindowId(9), DockWindowRole::Menu);
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            100,
        );
        assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe0"));
        for keysym in "draft".chars().map(|ch| ch as u32) {
            assert!(app.menu_key(keysym));
        }
        let ctrl = tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        };
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        assert!(app.menu_key(0xff08));
        assert!(app.models.wifi.password_buffer.text().is_empty());
        let edit_row = app
            .live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
            .expect("password entry row");
        let model = app.live_menu_model().unwrap();
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_right = panel.right() - crate::menu::MENU_PAD;
        let eye_x =
            row_right - crate::menu::ROW_R - app.typed_config.appearance.menu.emoji_size / 2.0;
        let (_, eye_y) = menu_row_point(&app, edit_row);
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x: eye_x,
                y: eye_y,
                modifiers: Default::default(),
                serial: None,
            },
            150,
        );
        assert!(app.models.wifi.password_visible);
        assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe0"));
        for keysym in "secret".chars().map(|ch| ch as u32) {
            assert!(app.menu_key(keysym));
        }
        assert_eq!(app.models.wifi.password_buffer.text(), "secret");
        assert!(app.menu_key(0xff0d));
        let connected_with_password = calls.lock().unwrap().iter().any(|call| {
            call["domain"] == "wifi"
                && call["member"] == "connectWifi"
                && call["args"][0] == "Cafe0"
                && call["args"][1] == "secret"
        });
        assert!(connected_with_password);
        assert!(app.models.wifi.password_for.is_none());

        app.models.refresh_wifi_menu(&mut app.backend);
        app.sync_open_menu_panel();
        let target = app
            .live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| matches!(&row.kind, crate::menu::RowKind::Menu { text, .. } if text == "Cafe1"))
            .expect("Cafe1 row");
        let (x, y) = menu_row_point(&app, target);
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            200,
        );
        assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe1"));
        assert!(app.menu_key(0xff1b));
        assert!(app.models.wifi.password_for.is_none());
        assert!(app.models.wifi.password_buffer.text().is_empty());
    }

    #[test]
    fn menu_pointer_scrolls_settings_and_toggles_rows_and_capture_overlay_runs_still() {
        let mut app = app("menu-pointer");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        let rows = app.live_menu_model().unwrap().rows;
        assert!(rows.len() > app.typed_config.appearance.menu.max_rows);
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Axis { dx: 0.0, dy: 90.0 },
                source: RuntimeInputSource::Pointer,
                x: 280.0,
                y: 148.0,
                modifiers: Default::default(),
                serial: None,
            },
            100,
        );
        assert!(app.menus.scroll > 0.0);
        let target = app
            .live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| matches!(&row.kind, crate::menu::RowKind::Menu { text, .. } if text == "Record audio"))
            .expect("audio row");
        let (x, y) = menu_row_point(&app, target);
        let before = app.typed_config.screengrab.audio;
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            200,
        );
        assert_ne!(app.typed_config.screengrab.audio, before);

        app.menus.open = Some(MenuKind::ScreengrabCapture);
        app.menus.capture_video = false;
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x: 10.0,
                y: 10.0,
                modifiers: Default::default(),
                serial: None,
            },
            300,
        );
        assert_eq!(app.typed_config.screengrab.capture_mode, "fullscreen");
        app.tick(380);
        let recorded = calls.lock().unwrap().clone();
        assert!(recorded.iter().any(|call| {
            call["domain"] == "screengrab"
                && call["member"] == "resolveGeometry"
                && call["args"][0] == "fullscreen"
        }));
        assert!(
            recorded
                .iter()
                .any(|call| { call["domain"] == "screengrab" && call["member"] == "takeStill" })
        );
    }

    #[test]
    fn screengrab_settings_inline_entries_edit_commit_cancel_and_keep_controls() {
        let mut app = app("settings-edit");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);

        let storage_label = app.typed_config.appearance.icons.screengrab_storage.clone();
        let row = settings_row(&app, &storage_label);
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 50);
        let ctrl = tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        };
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        for ch in "/tmp/shots".chars() {
            assert!(app.menu_key(ch as u32));
        }
        assert!(app.menu_key(0xff0d));
        assert_eq!(app.typed_config.screengrab.dir, "/tmp/shots");
        assert_eq!(
            app.config.get("screengrab.dir"),
            Some(&serde_json::json!("/tmp/shots"))
        );

        let row = settings_row(&app, "Filename");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 100);
        assert!(matches!(
            app.menus.edit.as_ref().map(|edit| edit.field),
            Some(crate::menu::ScreengrabField::NameTemplate)
        ));
        for ch in "abc".chars() {
            assert!(app.menu_key(ch as u32));
        }
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        assert!(app.menu_key(0xff08));
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");
        for ch in "shot".chars() {
            assert!(app.menu_key(ch as u32));
        }
        assert!(app.menu_key(0xff08));
        assert!(app.menu_key('t' as u32));
        assert!(app.menu_key(0xff0d));
        assert_eq!(app.typed_config.screengrab.name_template, "shot");
        assert_eq!(
            app.config.get("screengrab.nameTemplate"),
            Some(&serde_json::json!("shot"))
        );
        assert!(app.menus.edit.is_none());

        let row = settings_row(&app, "Filename");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 200);
        assert!(app.menu_key('-' as u32));
        assert!(app.menu_key('x' as u32));
        assert!(app.menu_key(0xff1b));
        assert_eq!(app.typed_config.screengrab.name_template, "shot");
        assert!(app.menus.edit.is_none());

        app.config
            .set("screengrab.format", serde_json::json!("jpg"))
            .unwrap();
        app.sync_config();
        app.sync_open_menu_panel();
        let row = settings_row(&app, "JPEG quality");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 300);
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        for ch in "999".chars() {
            assert!(app.menu_key(ch as u32));
        }
        assert!(app.menu_key(0xff0d));
        assert_eq!(app.typed_config.screengrab.jpeg_quality, 100.0);

        let row = settings_row(&app, "Frame rate");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 400);
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        for ch in "300".chars() {
            assert!(app.menu_key(ch as u32));
        }
        assert!(app.menu_key(0xff0d));
        assert_eq!(app.typed_config.screengrab.framerate, 240.0);

        let row = menu_row(&app, "Still format");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 500);
        assert_eq!(app.typed_config.screengrab.format, "png");

        let row = menu_row(&app, "Record audio");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        let before_audio = app.typed_config.screengrab.audio;
        menu_press(&mut app, x, y, 600);
        assert_ne!(app.typed_config.screengrab.audio, before_audio);

        app.apply_menu_action(crate::menu::MenuAction::SgReset, 700);
        let defaults = crate::config::DockConfig::default();
        assert_eq!(
            app.typed_config.screengrab.name_template,
            defaults.screengrab.name_template
        );
        assert_eq!(
            app.typed_config.screengrab.jpeg_quality,
            defaults.screengrab.jpeg_quality
        );
        assert_eq!(
            app.typed_config.screengrab.framerate,
            defaults.screengrab.framerate
        );
        assert_eq!(app.typed_config.screengrab.audio, defaults.screengrab.audio);
    }

    #[test]
    fn dock_text_entries_ignore_modifier_keys_and_keep_shortcuts() {
        let mut app = app("modifier-entries");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        let row = settings_row(&app, "Filename");
        scroll_menu_to_row(&mut app, row);
        let (x, y) = menu_row_point(&app, row);
        menu_press(&mut app, x, y, 50);
        let ctrl = tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        };
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        assert!(app.menu_key(0xff08));
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");
        for ch in "ab".chars() {
            assert!(app.menu_key(ch as u32));
        }
        assert!(app.menu_key_with(0xff08, ctrl, None));
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");
        for ch in "ab".chars() {
            assert!(app.menu_key(ch as u32));
        }
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            assert!(app.menu_key_with(keysym, tinshell_app::KeyModifiers::default(), None));
            app.handle_window_event(
                &WindowEvent::Key {
                    window: WindowId(9),
                    keycode: 0,
                    keysym: Some(keysym),
                    utf8: None,
                    pressed: false,
                    modifiers: tinshell_app::KeyModifiers::default(),
                },
                60,
            );
        }
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "ab");
        assert!(app.menu_key(0xff51));
        assert!(app.menu_key(0xff53));
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "ab");
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        assert!(app.menu_key(0xff08));
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");

        app.menus.open = Some(MenuKind::Wifi);
        app.models.wifi.password_for = Some("Cafe0".into());
        app.models.wifi.password_buffer.set_text("");
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03] {
            assert!(app.menu_key_with(keysym, tinshell_app::KeyModifiers::default(), None));
        }
        assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe0"));
        assert!(app.models.wifi.password_buffer.text().is_empty());
        assert!(app.menu_key_with(
            u32::from('p'),
            tinshell_app::KeyModifiers::default(),
            Some("p")
        ));
        assert_eq!(app.models.wifi.password_buffer.text(), "p");
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(9),
                keycode: 0,
                keysym: Some(0xffeb),
                utf8: None,
                pressed: false,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            70,
        );
        assert_eq!(app.models.wifi.password_buffer.text(), "p");
        assert!(app.menu_key_with('a' as u32, ctrl, None));
        assert!(app.menu_key(0xff08));
        assert!(app.models.wifi.password_buffer.text().is_empty());
        assert!(app.menu_key(0xff1b));
        assert!(app.models.wifi.password_for.is_none());
    }

    #[test]
    fn lock_session_notifications_step_toggles_dnd_through_the_applet_domain() {
        struct NotifyFake {
            calls: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
        }
        impl tinshell_applets::domains::Domain for NotifyFake {
            fn name(&self) -> &'static str {
                "notifications"
            }
            fn members(&self) -> &'static [&'static str] {
                &["isDndEnabled", "setDnd"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                if member == "setDnd" {
                    let desired = args[0].as_bool().expect("bool setDnd argument");
                    self.calls.lock().unwrap().push(desired);
                    return Ok(serde_json::Value::Bool(desired));
                }
                Ok(serde_json::Value::Bool(false))
            }
        }
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(NotifyFake {
            calls: calls.clone(),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        let config = crate::config::DockConfig::default();
        let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
            std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
        crate::applet_live::execute_step_action(
            &mut backend,
            &mut models,
            &config,
            "lockSession",
            1,
            1_000,
            &external,
            std::path::Path::new("/tmp"),
        );
        assert_eq!(calls.lock().unwrap().as_slice(), &[true]);
        assert!(models.lock_session.dnd_enabled);
        assert_eq!(models.step_emojis("lockSession", &config)[1], "\u{f1f6}");
        crate::applet_live::execute_step_action(
            &mut backend,
            &mut models,
            &config,
            "lockSession",
            1,
            2_000,
            &external,
            std::path::Path::new("/tmp"),
        );
        assert_eq!(calls.lock().unwrap().as_slice(), &[true, false]);
        assert!(!models.lock_session.dnd_enabled);
        assert_eq!(models.step_emojis("lockSession", &config)[1], "\u{f0f3}");
    }

    #[test]
    fn performance_drift_restore_reapplies_stored_profile_once() {
        struct ProfileFake {
            writes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        }
        impl tinshell_applets::domains::Domain for ProfileFake {
            fn name(&self) -> &'static str {
                "power-profile"
            }
            fn members(&self) -> &'static [&'static str] {
                &[
                    "readProfile",
                    "profileStore.get",
                    "profileStore.set",
                    "writeProfile",
                ]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "readProfile" => Ok(serde_json::json!("performance")),
                    "profileStore.get" => Ok(serde_json::json!("balanced")),
                    "writeProfile" => {
                        self.writes
                            .lock()
                            .unwrap()
                            .push(args[0].as_str().unwrap_or("").to_string());
                        Ok(serde_json::Value::Null)
                    }
                    _ => Ok(serde_json::json!(true)),
                }
            }
        }
        let mut backend = tinshell_applets::Backend::empty();
        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        backend.register_domain(Box::new(ProfileFake {
            writes: writes.clone(),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        models.performance.auto_mode = false;
        let config = crate::config::DockConfig::default();
        models.refresh_group(&mut backend, &config, "performance", 1_000, None, None);
        assert_eq!(models.performance.profile, "balanced");
        assert_eq!(writes.lock().unwrap().as_slice(), ["balanced"]);
        models.refresh_group(&mut backend, &config, "performance", 2_000, None, None);
        assert_eq!(writes.lock().unwrap().len(), 1);
    }

    #[test]
    fn idle_tick_skips_full_work_until_deadline_or_scene_dirty() {
        let mut app = app("idle-tick");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Hide);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.router.note_geometry_commit(-1000.0);
        app.host_tick(10_000);
        let deadline = app.cached_deadline_ms().expect("dock deadline");
        assert!(deadline > 10_000);
        let full = app.full_tick_count;
        for _ in 0..16 {
            app.host_tick(10_001);
        }
        assert_eq!(
            app.full_tick_count, full,
            "idle host ticks before the deadline skip full timer work"
        );
        app.mark_scene_dirty();
        app.host_tick(10_002);
        assert_eq!(app.full_tick_count, full + 1);
        let due = app.cached_deadline_ms().expect("dock deadline");
        app.host_tick(due);
        assert_eq!(app.full_tick_count, full + 2);
    }

    #[test]
    fn window_event_keeps_bindings_revision_until_signature_changes() {
        use tinshell_app::WindowApplication;
        let mut app = app("binding-event");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Hide);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.router.note_geometry_commit(-1000.0);
        app.tick(10_000);
        let revision = app.bindings_revision;
        WindowApplication::window_event(
            &mut app,
            "pill",
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: true,
            },
        );
        app.tick(10_000);
        assert_eq!(
            app.bindings_revision, revision,
            "window events without binding changes reuse the revision"
        );
        app.mark_scene_dirty();
        app.tick(10_000);
        assert_eq!(app.bindings_revision, revision);
        app.commit_position("top-left");
        app.mark_scene_dirty();
        app.tick(10_000);
        assert_ne!(
            app.bindings_revision, revision,
            "layout changes still bump the bindings revision"
        );
    }

    #[test]
    fn idle_ticks_keep_dock_fingerprints_and_samples_stable() {
        let mut app = app("idle-fp");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Hide);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.router.note_geometry_commit(-1000.0);
        for _ in 0..64 {
            app.tick(10_000);
        }
        assert!(
            app.next_deadline_ms()
                .is_none_or(|deadline| deadline > 10_000)
        );
        let before = app.scene_window_fingerprints();
        let refreshes = app.sample_refresh_count;
        for _ in 0..8 {
            app.tick(10_000);
        }
        assert_eq!(app.sample_refresh_count, refreshes);
        assert_eq!(app.scene_window_fingerprints(), before);
    }

    #[test]
    fn media_applet_stays_visible_while_external_player_plays_past_idle_and_hides_on_no_player() {
        let mut app = app("media-external");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.router.note_geometry_commit(-1000.0);
        app.models.apply_media_update(
            &serde_json::json!({"event": [{
                "playing": true,
                "noPlayer": false,
                "positionUs": 0,
                "lengthUs": 180_000_000,
                "player": "chromium",
                "title": "Song",
                "artist": "Artist",
                "sampledAtUs": 1_000_000
            }]}),
            &app.typed_config,
            1_000.0,
        );
        app.sync_model_visibility();
        app.row.settle_animations();
        assert!(!app.models.media.hidden);
        assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
        for now in [1_000, 10_000, 100_000, 400_000] {
            app.host_now_ms = now;
            app.models.tick(&mut app.backend, &app.typed_config, now);
            let settled = app.sync_model_visibility();
            app.apply_route_events(settled, now as f64);
            assert!(!app.models.media.hidden);
            assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
        }
        app.models.apply_media_update(
            &serde_json::json!({"event": [{
                "playing": false,
                "noPlayer": true,
                "positionUs": 0,
                "lengthUs": 0,
                "player": "",
                "title": "",
                "artist": "",
                "sampledAtUs": 401_000_000
            }]}),
            &app.typed_config,
            401_000.0,
        );
        app.sync_model_visibility();
        assert!(app.models.media.hidden);
        assert!(app.row.entry("media").is_some_and(|entry| entry.hidden));
    }

    #[test]
    fn closed_media_progress_quantizes_pill_invalidations_and_hidden_skips_ticks() {
        let mut app = app("media-progress");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.router.note_geometry_commit(-1000.0);
        app.models.apply_media_update(
            &serde_json::json!({"event":[{
                "playing": true,
                "noPlayer": false,
                "positionUs": 0,
                "lengthUs": 180_000_000,
                "player": "chromium",
                "title": "",
                "artist": "",
                "sampledAtUs": 1_000_000
            }]}),
            &app.typed_config,
            1_000.0,
        );
        app.sync_model_visibility();
        app.row.settle_animations();
        for deadline in app.backend_poll_deadlines.values_mut() {
            *deadline = 100_000;
        }
        app.tick_with_clock(1_000, Some(DialTime::fixed(8, 0, 0)));
        assert!(app.models.media.visible);
        assert!(!app.models.media.panel_open);
        assert_eq!(app.models.media.progress_next_ms, Some(2_000.0));

        let before = app.scene_window_fingerprints();
        let refreshes = app.sample_refresh_count;
        for now in (1_050..=1_950).step_by(50) {
            app.tick_with_clock(now, Some(DialTime::fixed(8, 0, 0)));
        }
        assert_eq!(app.sample_refresh_count, refreshes);
        assert_eq!(app.scene_window_fingerprints(), before);

        app.tick_with_clock(2_000, Some(DialTime::fixed(8, 0, 0)));
        assert_eq!(app.models.media.progress_next_ms, Some(3_000.0));
        assert_ne!(app.scene_window_fingerprints()[0].1, before[0].1);

        app.models.media.hidden = true;
        app.sync_model_visibility();
        app.row.settle_animations();
        app.refresh_live_samples();
        app.tick_with_clock(2_100, Some(DialTime::fixed(8, 0, 0)));
        assert!(!app.models.media.visible);
        assert!(app.models.media.progress_next_ms.is_none());
    }

    #[test]
    fn sample_refreshes_keep_bindings_revision_stable_until_layout_changes() {
        let mut app = app("binding-revision");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.row.settle_animations();
        app.refresh_live_samples();
        let revision = app.bindings_revision;
        let signature = app.binding_signature;

        app.models.performance.cpu = 41.0;
        app.refresh_live_samples();
        app.refresh_live_samples();
        assert_eq!(app.bindings_revision, revision);
        assert_eq!(app.binding_signature, signature);

        app.commit_position("top-left");
        app.sync_model_visibility();
        app.row.settle_animations();
        app.refresh_live_samples();
        assert_ne!(app.bindings_revision, revision);
    }

    #[test]
    fn hidden_applet_samples_and_unused_row_fields_do_not_change_fingerprint() {
        let mut app = app("hidden-fp");
        app.apply_overflow_mode(OverflowMode::Auto);
        app.sync_model_visibility();
        app.row.set_applet_hidden("volume", true);
        app.refresh_live_samples();
        let before = app.scene_window_fingerprints();
        if let Some(volume) = app.samples.get_mut("volume") {
            volume.percent = Some(11.0);
            if let Some(live) = &mut volume.live {
                live.value = 11.0;
                live.muted = !live.muted;
            }
        }
        app.row.entry_mut("volume").unwrap().region_oh += 24.0;
        app.row.entry_mut("overflow").unwrap().region_oh += 12.0;
        app.refresh_scene_fingerprints();
        assert_eq!(app.scene_window_fingerprints(), before);
    }

    #[test]
    fn hover_and_fade_changes_mark_only_pill_fingerprint() {
        let mut app = app("pill-only");
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.tick(100);
        let before = app.scene_window_fingerprints();
        app.clock.cursor_in_overflow = true;
        app.mark_scene_dirty();
        app.tick(110);
        let hovered = app.scene_window_fingerprints();
        assert_ne!(hovered[0].1, before[0].1);
        assert_eq!(hovered[1], before[1]);
        assert_eq!(hovered[2], before[2]);
        app.fade_out(110.0);
        app.tick(310);
        let faded = app.scene_window_fingerprints();
        assert_ne!(faded[0].1, hovered[0].1);
        assert_eq!(faded[1], before[1]);
        assert_eq!(faded[2], before[2]);
    }

    fn send_pointer(app: &mut DockApp, kind: PointerKind, x: f64, y: f64, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind,
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            now_ms,
        );
    }

    fn send_touch(app: &mut DockApp, phase: TouchPhase, x: f64, y: f64, now_ms: u64) {
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase,
                id: 1,
                x,
                y,
            },
            now_ms,
        );
    }

    fn overflow_clock_fade(app: &DockApp) -> f64 {
        let sample = app.samples.get("overflow").expect("overflow sample");
        let Some(crate::render::LiveVisual::Step(step)) = sample.visual.as_ref() else {
            panic!("overflow sample is a step visual");
        };
        match step.icon {
            crate::live::StepIcon::Overflow { clock_fade, .. } => clock_fade,
            ref other => panic!("overflow icon expected, got {other:?}"),
        }
    }

    fn assert_overflow_clock_view_now(app: &DockApp, context: &str) {
        assert!(!app.row.is_move_mode(), "{context}: still in move mode");
        assert!(!app.row.is_revealed(), "{context}: overflow still revealed");
        assert!(
            app.clock.fade > 0.999,
            "{context}: clock fade {}",
            app.clock.fade
        );
        assert!(
            !app.clock_timeline.reappear_pending(),
            "{context}: clock reappear still pending"
        );
        assert!(
            app.clock_timeline.next_deadline_ms().is_none(),
            "{context}: clock fade timer still pending"
        );
        assert!(!app.clock.panel_toggled, "{context}: parked panel state");
        assert!(
            !app.clock.cursor_in_overflow,
            "{context}: parked overflow state"
        );
        assert!(
            !app.row.is_overflow_panel_open(),
            "{context}: overflow panel still open"
        );
        assert!(
            app.models.overflow.display < 3.0,
            "{context}: overflow disc still parked on the move option"
        );
        assert!(
            app.clock_deadline_ms.is_some(),
            "{context}: clock tick deadline not rearmed"
        );
        assert_eq!(
            overflow_clock_fade(app),
            1.0,
            "{context}: overflow applet is not painting the clock face"
        );
    }

    fn move_clock_app_with_mode(name: &str, mode: crate::state::OverflowMode) -> DockApp {
        let mut app = app(name);
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(mode);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
        app.run_step_action("overflow", 3, 1_000);
        assert!(app.row.is_move_mode());
        app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
        app.tick_with_clock(1_700, Some(DialTime::fixed(8, 9, 11)));
        assert!(app.clock.fade <= 0.001);
        app
    }

    fn move_clock_app(name: &str) -> DockApp {
        move_clock_app_with_mode(name, crate::state::OverflowMode::Show)
    }

    fn assert_overflow_clock_crossfades_and_stays(app: &mut DockApp, exit_ms: u64, context: &str) {
        assert!(!app.row.is_move_mode(), "{context}: still in move mode");
        assert!(!app.row.is_revealed(), "{context}: overflow still revealed");
        assert!(
            !app.row.is_overflow_panel_open(),
            "{context}: overflow panel still open"
        );
        assert!(
            !app.clock.panel_toggled && !app.clock.cursor_in_overflow,
            "{context}: parked overflow flags"
        );
        assert!(
            app.clock.fade < 0.01,
            "{context}: clock snapped to {}",
            app.clock.fade
        );
        let frame = app.next_deadline_ms().expect("crossfade frame deadline");
        assert!(
            frame > exit_ms && frame <= exit_ms + 32,
            "{context}: frame deadline {frame} after exit {exit_ms}"
        );
        app.tick(frame);
        assert!(
            app.clock.fade > 0.0 && app.clock.fade < 1.0,
            "{context}: crossfade did not progress: {}",
            app.clock.fade
        );
        assert!((overflow_clock_fade(app) - app.clock.fade).abs() < 0.02);
        let done = exit_ms + app.typed_config.timing.pill_anim.ceil() as u64 + 2;
        app.tick(done);
        assert_overflow_clock_view_now(app, context);
        let later = done + 700;
        app.tick(later);
        app.tick(later + app.typed_config.appearance.clock.reappear_ms.ceil() as u64 + 20);
        assert_eq!(app.clock.fade, 1.0, "{context}: clock did not stay");
        assert_eq!(overflow_clock_fade(app), 1.0);
        assert!(!app.clock_timeline.reappear_pending());
        assert!(app.router.hover_target.is_none());
        assert!(app.router.touch_press_at_ms.is_none());
    }

    fn touch_drag_overflow(app: &mut DockApp, x: f64, y: f64, start_ms: u64) -> u64 {
        send_touch(app, TouchPhase::Down, x, y, start_ms);
        let mut now = start_ms;
        for step in 1..=12 {
            now += 10;
            send_touch(app, TouchPhase::Motion, x, y - 60.0 * step as f64, now);
        }
        now += 10;
        send_touch(app, TouchPhase::Up, x, y - 720.0, now);
        assert!(
            app.row.move_snap_pos().is_some(),
            "touch drag dropped on a snap target"
        );
        now
    }

    fn continuous_point(app: &DockApp, name: &str, value: f64) -> (f64, f64) {
        let (x, _) = point_for(app, name);
        let y = crate::panels::value_to_icon_centre_y(
            &app.typed_config,
            app.row.geometry(),
            value,
            0.0,
            100.0,
        );
        (x, y)
    }

    fn overflow_step_point(app: &DockApp, step: f64) -> (f64, f64) {
        let count = app.models.step_emojis("overflow", &app.typed_config).len();
        let (x, _) = point_for(app, "overflow");
        let y = crate::applet_live::step_coord_for_value(
            &app.typed_config,
            app.row.geometry(),
            step,
            count,
        );
        (x, y)
    }

    struct ControlFake {
        name: &'static str,
        calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }

    impl tinshell_applets::domains::Domain for ControlFake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn members(&self) -> &'static [&'static str] {
            match self.name {
                "volume" => &["setVolume", "setMuted", "volumeState"],
                _ => &["setScreenBrightness", "brightnessState"],
            }
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push(serde_json::json!({
                "domain": self.name,
                "member": member,
                "args": args,
            }));
            Ok(serde_json::Value::Null)
        }
    }

    fn control_backend(
        calls: &std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    ) -> tinshell_applets::Backend {
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(ControlFake {
            name: "volume",
            calls: calls.clone(),
        }));
        backend.register_domain(Box::new(ControlFake {
            name: "brightness",
            calls: calls.clone(),
        }));
        backend
    }

    #[test]
    fn overflow_click_and_drag_select_steps_without_closing_on_press() {
        let mut app = volume_app("overflow-select");
        app.backend = tinshell_applets::Backend::empty();
        app.apply_overflow_mode(OverflowMode::Auto);
        app.sync_model_visibility();
        app.commit_position("top-right");
        app.set_screen_size(1440.0, 900.0);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1000);
        let (ox, oy) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            ox,
            oy,
            1000,
        );
        assert!(app.row.is_overflow_panel_open());
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            ox,
            oy,
            1010,
        );
        assert!(app.row.is_overflow_panel_open());
        app.tick(1300);
        app.tick(1400);

        let (dx, dy) = overflow_step_point(&app, 2.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            dx,
            dy,
            1500,
        );
        assert!(app.models.pointer_drag.is_some());
        let (tx, ty) = overflow_step_point(&app, 1.0);
        send_pointer(&mut app, PointerKind::Motion, tx, ty, 1510);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            tx,
            ty,
            1520,
        );
        assert!(app.row.is_overflow_panel_open());
        assert_eq!(app.row.mode(), OverflowMode::Auto);
        app.tick(2000);
        assert_eq!(app.row.mode(), OverflowMode::Show);
        assert!(!app.live.panel.closing);
        assert!(app.row.is_overflow_panel_open());
        let (ox, oy) = point_for(&app, "overflow");
        send_pointer(&mut app, PointerKind::Motion, ox, oy, 2200);
        pointer_leave(&mut app, 2300);
        app.tick(2520);
        assert!(app.live.panel.closing);
        app.tick(2820);
        assert!(!app.row.is_overflow_panel_open());

        app.apply_overflow_mode(OverflowMode::Auto);
        app.sync_model_visibility();
        app.tick(3000);
        let (ox, oy) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            ox,
            oy,
            3000,
        );
        assert!(app.row.is_overflow_panel_open());
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            ox,
            oy,
            3010,
        );
        app.tick(3300);
        app.tick(3400);
        let (cx, cy) = overflow_step_point(&app, 1.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            cx,
            cy,
            3500,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            cx,
            cy,
            3510,
        );
        assert!(app.row.is_overflow_panel_open());
        app.tick(4000);
        assert_eq!(app.row.mode(), OverflowMode::Show);
        assert!(!app.live.panel.closing);
        assert!(app.row.is_overflow_panel_open());
        let (ox, oy) = point_for(&app, "overflow");
        send_pointer(&mut app, PointerKind::Motion, ox, oy, 4200);
        pointer_leave(&mut app, 4300);
        app.tick(4520);
        assert!(app.live.panel.closing);
        app.tick(4820);
        assert!(!app.row.is_overflow_panel_open());
    }

    fn step_point(app: &DockApp, key: &str, step: f64) -> (f64, f64) {
        let count = app.models.step_emojis(key, &app.typed_config).len();
        let (x, y) = point_for(app, key);
        let coord = crate::applet_live::step_coord_for_value(
            &app.typed_config,
            app.row.geometry(),
            step,
            count,
        );
        match app.row.geometry().grow_axis {
            crate::layout::Axis::Y => (x, coord),
            crate::layout::Axis::X => (coord, y),
        }
    }

    fn assert_step_click_visit(
        app: &mut DockApp,
        key: &str,
        selected_step: f64,
        resting: f64,
        start_ms: u64,
    ) -> u64 {
        let before = app.models.step_live(key).unwrap().display;
        assert!(
            (before - resting).abs() <= 0.001,
            "{key}: click visit starts on resting {resting}, got {before}"
        );
        let (x, y) = step_point(app, key, selected_step);
        send_pointer(
            app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            start_ms,
        );
        send_pointer(
            app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            start_ms + 10,
        );
        let release = start_ms + 10;
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let snap_mid = release + (snap / 2.0).ceil() as u64;
        app.tick(snap_mid);
        let mid = app.models.step_live(key).unwrap().display;
        let (lo, hi) = (resting.min(selected_step), resting.max(selected_step));
        assert!(
            mid > lo && mid < hi,
            "{key}: click visit mid-snap {mid} not between {lo} and {hi}"
        );
        let commit = release + snap.ceil() as u64;
        app.tick(commit);
        let committed = app.models.step_live(key).unwrap();
        assert!(
            (committed.display - selected_step).abs() <= 0.001,
            "{key}: click visit did not land on {selected_step}: {}",
            committed.display
        );
        assert!(
            (committed.target - resting).abs() <= 0.001,
            "{key}: click visit target {} not resting {resting}",
            committed.target
        );
        assert!(
            committed.is_animating(),
            "{key}: click return did not animate"
        );
        let return_mid = commit + (ext / 2.0).ceil() as u64;
        app.tick(return_mid);
        let mid_return = app.models.step_live(key).unwrap().display;
        assert!(
            mid_return > lo && mid_return < hi,
            "{key}: click return mid-glide {mid_return} not between {lo} and {hi}"
        );
        let done = commit + ext.ceil() as u64;
        app.tick(done);
        let settled = app.models.step_live(key).unwrap();
        assert!((settled.display - resting).abs() <= 0.001);
        assert!((settled.target - resting).abs() <= 0.001);
        assert!(!settled.is_animating());
        done
    }

    fn assert_step_drag_visit(
        app: &mut DockApp,
        key: &str,
        from_step: f64,
        to_step: f64,
        resting: f64,
        start_ms: u64,
    ) -> u64 {
        let before = app.models.step_live(key).unwrap().display;
        assert!((before - from_step).abs() <= 0.001);
        let coord_step = if to_step > from_step {
            to_step - 0.3
        } else {
            to_step + 0.3
        };
        let (x0, y0) = step_point(app, key, from_step);
        let (x1, y1) = step_point(app, key, coord_step);
        send_pointer(
            app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            start_ms,
        );
        send_pointer(app, PointerKind::Motion, x1, y1, start_ms + 10);
        let dragged = app.models.step_live(key).unwrap().display;
        assert!(
            (dragged - before).abs() > 0.5,
            "{key}: drag did not move disc from {before}, got {dragged}"
        );
        send_pointer(
            app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x1,
            y1,
            start_ms + 20,
        );
        let release = start_ms + 20;
        let selected = dragged.round().clamp(0.0, 3.0);
        assert!(
            (selected - to_step).abs() <= 0.001,
            "{key}: drag landed on {selected}, expected {to_step}"
        );
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let commit = release + snap.ceil() as u64;
        app.tick(commit);
        let committed = app.models.step_live(key).unwrap();
        assert!((committed.display - selected).abs() <= 0.001);
        assert!((committed.target - resting).abs() <= 0.001);
        assert!(committed.is_animating());
        let done = commit + ext.ceil() as u64;
        app.tick(done);
        let settled = app.models.step_live(key).unwrap();
        assert!((settled.display - resting).abs() <= 0.001);
        assert!((settled.target - resting).abs() <= 0.001);
        assert!(!settled.is_animating());
        done
    }

    #[test]
    fn all_applet_option_steps_animate_with_the_shared_eased_timeline() {
        let config = crate::config::DockConfig::default();
        let models = crate::applet_live::LiveModels::new();
        for key in [
            "performance",
            "media",
            "wifi",
            "bluetooth",
            "screengrab",
            "power",
            "keyboard",
            "lockSession",
            "overflow",
        ] {
            let count = models.step_emojis(key, &config).len();
            assert!(count >= 4, "{key} option count {count}");
            for from in 0..count {
                for to in 0..count {
                    if from == to {
                        continue;
                    }
                    let mut snapping = crate::applet_live::StepLive::new(from);
                    snapping.start_snap(to, 1_000.0, config.timing.step_snap);
                    assert_eq!(snapping.display, from as f64);
                    let mid = 1_000.0 + config.timing.step_snap / 2.0;
                    snapping.tick(mid, &config);
                    let expected = (from as f64 + to as f64) / 2.0;
                    assert!(
                        (snapping.display - expected).abs() < 1e-9,
                        "{key} snap {from}->{to} mid {}",
                        snapping.display
                    );
                    assert!(snapping.is_animating(), "{key} snap {from}->{to} stopped");
                    let commit = snapping.tick(1_000.0 + config.timing.step_snap, &config);
                    assert_eq!(commit, Some(to));
                    assert_eq!(snapping.display, to as f64);
                    assert!(!snapping.is_animating());

                    let mut external = crate::applet_live::StepLive::new(from);
                    external.start_external(to, 1_000.0, config.timing.external_change);
                    assert_eq!(external.display, from as f64);
                    let mid = 1_000.0 + config.timing.external_change / 2.0;
                    external.tick(mid, &config);
                    assert!(
                        (external.display - expected).abs() < 1e-9,
                        "{key} external {from}->{to} mid {}",
                        external.display
                    );
                    assert!(external.is_animating());
                    let commit = external.tick(1_000.0 + config.timing.external_change, &config);
                    assert_eq!(commit, None);
                    assert_eq!(external.display, to as f64);
                    assert!(!external.is_animating());
                }
            }
        }
    }

    #[test]
    fn pending_external_target_glides_after_snap_commit_and_drag_cancels_animation() {
        let config = crate::config::DockConfig::default();
        let mut live = crate::applet_live::StepLive::new(0);
        live.start_snap(2, 1_000.0, config.timing.step_snap);
        live.start_external(0, 1_050.0, config.timing.external_change);
        let commit = live.tick(1_000.0 + config.timing.step_snap, &config);
        assert_eq!(commit, Some(2));
        assert_eq!(live.display, 2.0);
        assert!(live.is_animating(), "external return glide did not start");
        live.tick(
            1_000.0 + config.timing.step_snap + config.timing.external_change / 2.0,
            &config,
        );
        assert!((live.display - 1.0).abs() < 1e-9);
        live.tick(
            1_000.0 + config.timing.step_snap + config.timing.external_change,
            &config,
        );
        assert_eq!(live.display, 0.0);
        assert!(!live.is_animating());

        let mut dragged = crate::applet_live::StepLive::new(0);
        dragged.start_snap(2, 1_000.0, config.timing.step_snap);
        dragged.tick(1_075.0, &config);
        dragged.drag_to(1.25);
        assert_eq!(dragged.display, 1.25);
        assert_eq!(dragged.target, 1.25);
        assert!(!dragged.is_animating());
        dragged.tick(1_125.0, &config);
        assert_eq!(dragged.display, 1.25);
    }

    #[test]
    fn bluetooth_and_wifi_off_to_scan_glide_back_instead_of_snapping() {
        for key in ["bluetooth", "wifi"] {
            let mut app = volume_app(&format!("{key}-off-scan"));
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, key, 1_000);
            app.tick(1_300);
            assert_eq!(app.panel_hub.current(), Some(key));
            let step = app.models.step_live(key).expect("step live");
            assert_eq!(step.display, 0.0);
            assert_eq!(step.target, 0.0);

            let (x, y) = step_point(&app, key, 2.0);
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                x,
                y,
                1_400,
            );
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                x,
                y,
                1_410,
            );
            let after_release = app.models.step_live(key).unwrap().display;
            assert_eq!(after_release, 0.0, "{key}: release snapped the disc");
            app.tick(1_485);
            let mid_snap = app.models.step_live(key).unwrap().display;
            assert!(
                mid_snap > 0.0 && mid_snap < 2.0,
                "{key}: off->scan snap jumped to {mid_snap}"
            );
            let commit_ms = 1_410 + app.typed_config.timing.step_snap as u64;
            app.tick(commit_ms);
            let committed = app.models.step_live(key).unwrap();
            assert_eq!(committed.display, 2.0, "{key}: scan selection did not land");
            assert_eq!(committed.target, 0.0);
            assert!(
                committed.is_animating(),
                "{key}: off snap-back did not animate"
            );
            let mid_return_ms = commit_ms + app.typed_config.timing.external_change as u64 / 2;
            app.tick(mid_return_ms);
            let mid_return = app.models.step_live(key).unwrap().display;
            assert!(
                mid_return > 0.0 && mid_return < 2.0,
                "{key}: scan->off return jumped to {mid_return}"
            );
            let done_ms = commit_ms + app.typed_config.timing.external_change as u64;
            app.tick(done_ms);
            let settled = app.models.step_live(key).unwrap();
            assert_eq!(settled.display, 0.0, "{key}: off target did not settle");
            assert_eq!(settled.target, 0.0);
            assert!(
                !settled.is_animating(),
                "{key}: return glide did not finish"
            );
        }
    }

    #[test]
    fn overflow_auto_collapses_after_hidden_applet_panel_closes() {
        let mut app = volume_app("overflow-auto-hidden-panel");
        app.apply_overflow_mode(OverflowMode::Auto);
        app.sync_model_visibility();
        app.commit_position("top-right");
        app.set_screen_size(1440.0, 900.0);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1000);
        pointer_enter(&mut app, "overflow", 1300);
        app.tick(1700);
        assert!(app.row.is_revealed());
        let (x, y) = point_for(&app, "volume");
        send_pointer(&mut app, PointerKind::Motion, x, y, 1800);
        app.tick(2500);
        pointer_leave(&mut app, 3000);
        for step in 1..=120 {
            app.tick(3000 + step * 100);
        }
        let dbg = format!(
            "revealed={} revealing={} cursor={:?} panels={:?} deadline={:?} live_panel={:?} overflow_open={}",
            app.row.is_revealed(),
            app.row.is_revealing(),
            app.row.cursor_inside(),
            app.row.panel_open_set(),
            app.row.next_deadline_ms(15000.0),
            app.live.panel.name,
            app.row.is_overflow_panel_open(),
        );
        assert!(
            !app.panel_hub.is_open(),
            "hidden applet panel stayed open: {dbg}"
        );
        assert!(
            !app.row.is_revealed(),
            "auto reveal stayed open after hidden panel closed: {dbg}"
        );
    }

    #[test]
    fn overflow_auto_mode_closes_after_leave_and_idle() {
        let mut app = volume_app("overflow-auto-close");
        app.backend = tinshell_applets::Backend::empty();
        app.apply_overflow_mode(OverflowMode::Auto);
        app.sync_model_visibility();
        app.commit_position("top-right");
        app.set_screen_size(1440.0, 900.0);
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1000);
        pointer_enter(&mut app, "overflow", 1300);
        app.tick(1600);
        assert!(app.row.is_overflow_panel_open());
        assert!(app.row.is_revealed());
        pointer_leave(&mut app, 2000);
        for step in 1..=80 {
            app.tick(2000 + step * 100);
        }
        let dbg = format!(
            "panel={:?} closing={} leave={:?} growth={} overflow_open={} revealed={} revealing={} keeper_cursor={:?} collapse={:?} hub={:?}",
            app.live.panel.name,
            app.live.panel.closing,
            app.live.panel.leave_deadline_ms,
            app.live.panel.growth,
            app.row.is_overflow_panel_open(),
            app.row.is_revealed(),
            app.row.is_revealing(),
            app.row.cursor_inside(),
            app.row.next_deadline_ms(10000.0),
            app.panel_hub.current(),
        );
        assert!(
            !app.row.is_overflow_panel_open(),
            "overflow panel stayed open: {dbg}"
        );
        assert!(!app.row.is_revealed(), "auto reveal stayed open");
        assert!(app.panel_hub.current().is_none());
    }

    fn settle_row_animations(app: &mut DockApp, mut t: u64) -> u64 {
        for _ in 0..400 {
            if !app.row.is_revealing() && !app.row.is_animating() {
                break;
            }
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            t = deadline.max(t + 1);
            app.tick(t);
        }
        t
    }

    #[test]
    fn tablet_mode_toggle_restores_distinct_overflow_slots() {
        for (mode, expanded) in [
            (OverflowMode::Auto, true),
            (OverflowMode::Hide, true),
            (OverflowMode::Auto, false),
        ] {
            let label = format!("{mode:?} expanded={expanded}");
            let mut app = overflow_dock_app("tablet-overflow", "top-middle", mode);
            app.models.tablet_seeded = true;
            app.models.tablet = true;
            app.sync_model_visibility();
            let mut t = settle_row_animations(&mut app, 1_000);
            app.router.note_geometry_commit(-1_000.0);
            if expanded {
                pointer_enter(&mut app, "overflow", t + 100);
                t = settle_row_animations(&mut app, t + 200);
                assert!(app.row.is_revealed(), "{label}: overflow did not reveal");
                assert!(
                    app.row
                        .entry("workspaces")
                        .is_some_and(|entry| !entry.hidden),
                    "{label}: workspaces hidden after reveal in tablet mode"
                );
            }
            let before_slots: Vec<(String, f64)> = app
                .row
                .entries()
                .iter()
                .map(|entry| (entry.name.clone(), entry.slot))
                .collect();
            let before_spec = app.layer_specs()[0].clone();
            let before_alloc = app
                .row
                .allocation_band(app.typed_config.layout.icon_size)
                .unwrap();
            let before_width = (before_alloc.1 - before_alloc.0).round() as u32;
            let before_revision = app.bindings_revision;
            let before_fingerprints = app.scene_window_fingerprints();
            app.models.tablet = false;
            app.sync_model_visibility();
            t = settle_row_animations(&mut app, t + 100);
            if expanded {
                assert!(
                    app.row.is_revealed(),
                    "{label}: tablet deactivation collapsed the reveal immediately"
                );
                for name in ["workspaces", "keyboard"] {
                    let entry = app.row.entry(name).expect(name);
                    assert!(
                        !entry.hidden,
                        "{label}: {name} vanished before overflow collapse"
                    );
                }
                assert_eq!(
                    app.layer_specs()[0].wire_size(),
                    before_spec.wire_size(),
                    "{label}: tablet deactivation resized the pill in one frame"
                );
                assert_eq!(
                    app.layer_specs()[0].margins,
                    before_spec.margins,
                    "{label}: tablet deactivation moved the pill in one frame"
                );
                for (name, slot) in &before_slots {
                    if let Some(entry) = app.row.entry(name) {
                        assert!(
                            (entry.slot - *slot).abs() < 0.001,
                            "{label}: {name} slot jumped on tablet deactivation"
                        );
                    }
                }
            } else {
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} stayed visible while collapsed in laptop mode"
                    );
                }
            }
            let overflow_slot = app.row.entry("overflow").unwrap().slot;
            let mut seen: Vec<(f64, String)> = Vec::new();
            for entry in app.row.entries() {
                if entry.hidden || entry.name == "overflow" {
                    continue;
                }
                assert!(
                    (entry.slot - overflow_slot).abs() >= 0.5,
                    "{label}: {} stacked on overflow slot",
                    entry.name
                );
                for (slot, other) in &seen {
                    assert!(
                        (entry.slot - *slot).abs() >= 0.5,
                        "{label}: {} stacked on {other} slot {slot}",
                        entry.name
                    );
                }
                seen.push((entry.slot, entry.name.clone()));
            }

            if expanded {
                let leave_ms = t + 100;
                pointer_leave(&mut app, leave_ms);
                let mut now = leave_ms;
                for _ in 0..3000 {
                    if !app.row.is_revealed() && app.row.is_revealing() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                }
                assert!(!app.row.is_revealed(), "{label}: overflow did not collapse");
                assert!(app.row.is_revealing(), "{label}: collapse had no animation");
                for name in ["workspaces", "keyboard"] {
                    let entry = app.row.entry(name).expect(name);
                    assert!(
                        !entry.hidden,
                        "{label}: {name} hidden before collapse animation"
                    );
                    assert!(entry.suppressed, "{label}: {name} not fading in collapse");
                }
                for _ in 0..400 {
                    if !app.row.is_revealing() && !app.row.is_animating() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                }
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} stayed visible after collapse"
                    );
                }
                t = now;
            }
            let shrunk_alloc = app
                .row
                .allocation_band(app.typed_config.layout.icon_size)
                .unwrap();
            let shrunk_width = (shrunk_alloc.1 - shrunk_alloc.0).round() as u32;
            let min_delta = (2.0
                * (app.typed_config.layout.icon_size + app.typed_config.layout.spacing))
                .round() as u32;
            assert!(
                before_width >= shrunk_width + min_delta,
                "{label}: allocation width {before_width} -> {shrunk_width}, expected at least {min_delta} shrink"
            );
            assert_eq!(
                app.layer_specs()[0].wire_size().0,
                shrunk_width,
                "{label}: pill layer did not shrink to the new allocation"
            );
            assert_eq!(
                app.router.band_len.round() as u32,
                shrunk_width,
                "{label}: router band did not shrink to the new allocation"
            );
            assert_ne!(
                app.bindings_revision, before_revision,
                "{label}: bindings revision did not change after band shrink"
            );
            assert_ne!(
                app.scene_window_fingerprints(),
                before_fingerprints,
                "{label}: window fingerprints did not recompute after band shrink"
            );
            assert!(
                app.layer_specs()[0].margins != before_spec.margins
                    || app.layer_specs()[0].wire_size() != before_spec.wire_size(),
                "{label}: layer geometry did not recompute after shrink"
            );

            app.models.tablet = true;
            app.sync_model_visibility();
            t = settle_row_animations(&mut app, t + 100);
            app.router.note_geometry_commit(-1_000.0);
            if expanded {
                pointer_enter(&mut app, "overflow", t + 100);
                t = settle_row_animations(&mut app, t + 200);
                assert!(app.row.is_revealed(), "{label}: reveal did not reopen");
            }
            for name in ["workspaces", "keyboard"] {
                let entry = app.row.entry(name).expect(name);
                if expanded || !app.row.effective_hidden(name) {
                    assert!(
                        !entry.hidden,
                        "{label}: {name} did not return after tablet mode"
                    );
                }
            }
            let overflow_slot = app.row.entry("overflow").unwrap().slot;
            let mut seen: Vec<(f64, String)> = Vec::new();
            for entry in app.row.entries() {
                if entry.hidden || entry.name == "overflow" {
                    continue;
                }
                assert!(
                    (entry.slot - overflow_slot).abs() >= 0.5,
                    "{label}: laptop->tablet {} returned on overflow slot",
                    entry.name
                );
                for (slot, other) in &seen {
                    assert!(
                        (entry.slot - *slot).abs() >= 0.5,
                        "{label}: laptop->tablet {} stacked on {other} slot {slot}",
                        entry.name
                    );
                }
                seen.push((entry.slot, entry.name.clone()));
            }
            let restored_alloc = app
                .row
                .allocation_band(app.typed_config.layout.icon_size)
                .unwrap();
            assert_eq!(
                (restored_alloc.1 - restored_alloc.0).round() as u32,
                before_width,
                "{label}: tablet mode did not restore the allocation width"
            );
            let _ = t;
        }
    }

    #[test]
    fn tablet_deactivation_animates_out_only_when_overflow_collapses() {
        let mut app = overflow_dock_app("tablet-collapse-anim", "top-middle", OverflowMode::Hide);
        app.models.tablet_seeded = true;
        app.models.tablet = true;
        app.sync_model_visibility();
        let mut now = settle_row_animations(&mut app, 1_000);
        app.router.note_geometry_commit(-1_000.0);
        pointer_enter(&mut app, "overflow", now + 100);
        now = settle_row_animations(&mut app, now + 200);
        assert!(app.row.is_revealed());
        let start_slots: Vec<(String, f64)> = app
            .row
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot))
            .collect();
        let before_spec = app.layer_specs()[0].clone();
        let before_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let before_width = (before_alloc.1 - before_alloc.0).round() as u32;
        let before_revision = app.bindings_revision;
        let before_fingerprints = app.scene_window_fingerprints();
        app.models.tablet = false;
        app.sync_model_visibility();
        now = settle_row_animations(&mut app, now + 100);
        assert!(app.row.is_revealed());
        assert_eq!(app.layer_specs()[0].wire_size(), before_spec.wire_size());
        assert_eq!(app.layer_specs()[0].margins, before_spec.margins);
        for name in ["workspaces", "keyboard"] {
            let entry = app.row.entry(name).expect(name);
            assert!(!entry.hidden, "{name}: vanished while overflow expanded");
            assert_eq!(
                entry.slot,
                start_slots.iter().find(|(key, _)| key == name).unwrap().1,
                "{name}: slot jumped while overflow expanded"
            );
        }

        pointer_leave(&mut app, now + 100);
        now += 100;
        for _ in 0..3000 {
            if !app.row.is_revealed() && app.row.is_revealing() {
                break;
            }
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            now = deadline.max(now + 1);
            app.tick(now);
        }
        assert!(!app.row.is_revealed());
        assert!(app.row.is_revealing(), "collapse animation did not start");
        let start_slot = app.row.entry("workspaces").unwrap().slot;
        let mut frames: Vec<(f64, f64)> = Vec::new();
        for _ in 0..400 {
            if !app.row.is_revealing() && !app.row.is_animating() {
                break;
            }
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            now = deadline.max(now + 1);
            app.tick(now);
            if let Some(entry) = app.row.entry("workspaces")
                && !entry.hidden
                && entry.appear > 0.001
                && entry.appear < 0.999
            {
                frames.push((entry.appear, entry.slot));
            }
        }
        assert!(
            frames.len() >= 2,
            "tablet applet reverse animation had only {} frames: {frames:?}",
            frames.len()
        );
        assert!(
            frames[0].0 > frames.last().unwrap().0,
            "tablet applet fade did not progress: {frames:?}"
        );
        assert!(
            frames
                .iter()
                .any(|(_, slot)| (slot - start_slot).abs() > 0.5),
            "tablet applet did not glide out during collapse: {frames:?}"
        );
        assert!(
            app.row
                .entry("workspaces")
                .is_some_and(|entry| entry.hidden),
            "tablet applet did not finish hidden after collapse"
        );
        assert!(
            app.row.entry("keyboard").is_some_and(|entry| entry.hidden),
            "keyboard applet did not finish hidden after collapse"
        );
        let after_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let after_width = (after_alloc.1 - after_alloc.0).round() as u32;
        let min_delta = (2.0
            * (app.typed_config.layout.icon_size + app.typed_config.layout.spacing))
            .round() as u32;
        assert!(
            before_width >= after_width + min_delta,
            "pill allocation did not shrink after tablet applets collapsed: {before_width} -> {after_width}"
        );
        assert_eq!(app.layer_specs()[0].wire_size().0, after_width);
        assert_eq!(app.router.band_len.round() as u32, after_width);
        assert_ne!(app.bindings_revision, before_revision);
        assert_ne!(app.scene_window_fingerprints(), before_fingerprints);
        assert!(
            app.layer_specs()[0].wire_size() != before_spec.wire_size()
                || app.layer_specs()[0].margins != before_spec.margins,
            "pill layer geometry did not recompute after shrink"
        );
    }

    fn painted_alpha_span(app: &mut DockApp) -> (u32, u32, u32, u32) {
        let (width, height) = app.layer_specs()[0].wire_size();
        let surface = app.render_window("pill", width, height, 1.0).unwrap();
        let stride = surface.stride() as usize;
        let surface_width = surface.width() as usize;
        let surface_height = surface.height() as usize;
        let mut min_x = u32::MAX;
        let mut max_x = 0u32;
        let mut min_y = u32::MAX;
        let mut max_y = 0u32;
        surface
            .with_data(|data| {
                for y in 0..surface_height {
                    for x in 0..surface_width {
                        if data[y * stride + x * 4 + 3] > 0 {
                            min_x = min_x.min(x as u32);
                            max_x = max_x.max(x as u32);
                            min_y = min_y.min(y as u32);
                            max_y = max_y.max(y as u32);
                        }
                    }
                }
            })
            .unwrap();
        (min_x, max_x, min_y, max_y)
    }

    fn expected_visible_span(app: &DockApp) -> (f64, f64) {
        let icon = app.typed_config.layout.icon_size;
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for entry in app.row.entries() {
            if entry.hidden || (entry.suppressed && entry.appear <= 0.001) {
                continue;
            }
            let local = entry.slot - app.router.band_start;
            start = start.min(local);
            end = end.max(local + icon);
        }
        (start, end)
    }

    #[test]
    fn tablet_applet_collapse_settles_compact_pill_backdrop_and_input_region() {
        let mut app = overflow_dock_app("tablet-pill-shrink", "top-middle", OverflowMode::Auto);
        app.models.tablet_seeded = true;
        app.models.tablet = true;
        app.sync_model_visibility();
        let mut t = settle_row_animations(&mut app, 1_000);
        app.router.note_geometry_commit(-1_000.0);
        pointer_enter(&mut app, "overflow", t + 100);
        t = settle_row_animations(&mut app, t + 200);
        assert!(app.row.is_revealed());

        app.models.tablet = false;
        app.sync_model_visibility();
        t = settle_row_animations(&mut app, t + 100);
        assert!(app.row.is_revealed(), "tablet change collapsed reveal");
        pointer_leave(&mut app, t + 100);
        let mut now = t + 100;
        for _ in 0..3000 {
            if !app.row.is_revealed() && app.row.is_revealing() {
                break;
            }
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            now = deadline.max(now + 1);
            app.tick(now);
        }
        assert!(!app.row.is_revealed());
        for _ in 0..400 {
            if !app.row.is_revealing() && !app.row.is_animating() {
                break;
            }
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            now = deadline.max(now + 1);
            app.tick(now);
        }
        assert!(!app.row.is_revealing() && !app.row.is_animating());
        for name in ["workspaces", "keyboard"] {
            assert!(
                app.row.entry(name).is_some_and(|entry| entry.hidden),
                "{name} still visible after collapse"
            );
        }

        let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
        for entry in app.row.entries() {
            if entry.name != "overflow" && entry.hidden {
                continue;
            }
            let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
            assert!(
                (entry.slot - target).abs() < 0.001,
                "{} settled at {} instead of compact slot {target}",
                entry.name,
                entry.slot
            );
        }

        let layer_width = app.layer_specs()[0].wire_size().0;
        let (start, end) = expected_visible_span(&app);
        let expected_width = end - start;
        assert!(
            expected_width
                + (app.typed_config.layout.icon_size + app.typed_config.layout.spacing) * 2.0
                < f64::from(layer_width),
            "allocation band must keep the preallocated reveal envelope"
        );
        let (min_x, max_x, _, _) = painted_alpha_span(&mut app);
        assert!(
            (min_x as f64 - start).abs() <= 2.0,
            "painted pill starts at {min_x}, expected {start}"
        );
        assert!(
            (max_x as f64 + 1.0 - end).abs() <= 2.0,
            "painted pill ends at {max_x}, expected {end}"
        );
        let painted_width = f64::from(max_x + 1 - min_x);
        assert!(
            (painted_width - expected_width).abs() <= 2.0,
            "painted pill kept stale tablet gap: width {painted_width}, expected {expected_width}"
        );

        let region = app.router.input_region(&app.row, &app.typed_config);
        let min_region = region
            .rects()
            .iter()
            .map(|rect| rect.x)
            .min()
            .expect("input region rects");
        let max_region = region
            .rects()
            .iter()
            .map(|rect| rect.x + rect.width)
            .max()
            .expect("input region rects");
        assert!(
            (min_region as f64 - start).abs() <= 2.0,
            "input region starts at {min_region}, expected {start}"
        );
        assert!(
            (max_region as f64 - end).abs() <= 2.0,
            "input region ends at {max_region}, expected {end}"
        );
    }

    #[test]
    fn laptop_to_tablet_keeps_original_deferred_reveal_behaviour() {
        for expanded in [false, true] {
            let label = format!("expanded={expanded}");
            let mut app =
                overflow_dock_app("laptop-tablet-baseline", "top-middle", OverflowMode::Auto);
            app.models.tablet_seeded = true;
            app.models.tablet = false;
            app.sync_model_visibility();
            let mut t = settle_row_animations(&mut app, 1_000);
            app.router.note_geometry_commit(-1_000.0);
            if expanded {
                pointer_enter(&mut app, "overflow", t + 100);
                t = settle_row_animations(&mut app, t + 200);
                assert!(app.row.is_revealed(), "{label}: reveal did not open");
            }
            let before: Vec<(String, f64, bool)> = app
                .row
                .entries()
                .iter()
                .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
                .collect();
            app.models.tablet = true;
            app.sync_model_visibility();
            t = settle_row_animations(&mut app, t + 100);
            if expanded {
                assert!(
                    app.row.is_revealed(),
                    "{label}: reveal closed on tablet change"
                );
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} restored immediately while revealed"
                    );
                }
                for (name, slot, hidden) in &before {
                    let entry = app.row.entry(name).expect(name);
                    assert_eq!(entry.hidden, *hidden, "{label}: {name} hidden state moved");
                    assert!(
                        (entry.slot - *slot).abs() < 0.001,
                        "{label}: {name} slot moved while revealed"
                    );
                }
                assert!(!app.row.is_animating(), "{label}: reveal restore animated");
                let mut now = t + 100;
                app.clear_hover_state(now as f64);
                app.close_overflow_panel(now as f64);
                for _ in 0..3000 {
                    if !app.row.is_revealed() && !app.row.is_revealing() && !app.row.is_animating()
                    {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                }
                assert!(
                    !app.row.is_revealed(),
                    "{label}: reveal did not collapse revealed={} overflow_panel={} live={:?} auto_dl={:?} collapse_dl={} now={now} cursor={:?} touch={:?}",
                    app.row.is_revealed(),
                    app.row.is_overflow_panel_open(),
                    app.live.panel.name,
                    app.panel_auto_close.deadline_ms(),
                    app.row.has_collapse_deadline(),
                    app.row.cursor_inside(),
                    app.touch_holds
                );
                assert!(
                    !app.row.is_animating(),
                    "{label}: pending restore did not settle"
                );
            }
            for name in ["workspaces", "keyboard"] {
                let entry = app.row.entry(name).expect(name);
                assert!(
                    !entry.hidden,
                    "{label}: {name} did not return once collapsed"
                );
            }
            let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
            let overflow_slot = offsets["overflow"];
            let mut seen: Vec<(f64, String)> = Vec::new();
            for entry in app.row.entries() {
                if entry.hidden {
                    continue;
                }
                let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
                assert!(
                    (entry.slot - target).abs() < 0.001,
                    "{label}: {} settled at {} instead of {target}",
                    entry.name,
                    entry.slot
                );
                if entry.name != "overflow" {
                    assert!(
                        (entry.slot - overflow_slot).abs() >= 0.5,
                        "{label}: {} stacked on overflow slot",
                        entry.name
                    );
                    for (slot, other) in &seen {
                        assert!(
                            (entry.slot - *slot).abs() >= 0.5,
                            "{label}: {} stacked on {other}",
                            entry.name
                        );
                    }
                    seen.push((entry.slot, entry.name.clone()));
                }
            }
        }
    }

    fn laptop_tablet_frame_app(name: &str, position: &str) -> DockApp {
        let mut app = overflow_dock_app(name, position, OverflowMode::Auto);
        app.models.tablet_seeded = true;
        app.models.tablet = false;
        app.models.wifi.hidden = false;
        app.models.media.hidden = false;
        app.models.bluetooth.hidden = true;
        app.models.screengrab.hidden = true;
        app.sync_model_visibility();
        app
    }

    fn configured_pill_bridge(
        app: &mut DockApp,
    ) -> (WindowBridge, FramePresenter, WindowId, u32, u32) {
        let mut bridge = WindowBridge::new(1.0);
        let mut presenter = FramePresenter::new();
        bridge.sync(&mut presenter, app).unwrap();
        let pill = bridge.window_id("pill").unwrap();
        let (width, height) = app.layer_specs()[0].wire_size();
        presenter.configure(pill, width, height);
        bridge
            .handle_event(
                &mut presenter,
                app,
                &WindowEvent::Configure {
                    window: pill,
                    width,
                    height,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, app).unwrap(), 1);
        presenter.frames.clear();
        presenter.attempts.clear();
        presenter.duplicate_attempts = 0;
        (bridge, presenter, pill, width, height)
    }

    fn mark_presenter_fingerprint_dirty(
        app: &DockApp,
        bridge: &mut WindowBridge,
        last: &mut BTreeMap<&'static str, u64>,
    ) {
        for (key, fingerprint) in app.scene_window_fingerprints() {
            if last.insert(key, fingerprint) != Some(fingerprint)
                && let Some(window) = bridge.window_id(key)
            {
                bridge.mark_window_dirty(window);
            }
        }
    }

    fn assert_painted_entries_disjoint(app: &DockApp, label: &str) {
        let icon = app.typed_config.layout.icon_size;
        let mut painted: Vec<(String, f64)> = app
            .row
            .entries()
            .iter()
            .filter(|entry| !entry.hidden && entry.appear > 0.001)
            .map(|entry| (entry.name.clone(), entry.slot))
            .collect();
        painted.sort_by(|a, b| a.1.total_cmp(&b.1));
        for pair in painted.windows(2) {
            assert!(
                pair[1].1 >= pair[0].1 + icon - 0.5,
                "{label}: {} at {} overlaps {} at {}",
                pair[0].0,
                pair[0].1,
                pair[1].0,
                pair[1].1
            );
        }
    }

    #[test]
    fn laptop_to_tablet_waits_for_pill_extent_then_animates_disjoint_frames() {
        for position in ["top-left", "bottom-middle", "top-right", "left-top"] {
            let label = position;
            let mut app = laptop_tablet_frame_app("laptop-tablet-extent", position);
            let mut t = settle_row_animations(&mut app, 1_000);
            let (mut bridge, mut presenter, pill, w0, h0) = configured_pill_bridge(&mut app);
            let before: Vec<(String, f64, bool)> = app
                .row
                .entries()
                .iter()
                .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
                .collect();
            let overflow_start = app.row.entry("overflow").unwrap().slot;
            app.models.tablet = true;
            t += 16;
            app.tick(t);
            assert!(
                app.row.has_deferred_reconcile(),
                "{label}: restore was not staged for resize"
            );
            assert!(
                !app.row.is_animating(),
                "{label}: animation started before pill configure"
            );
            for (name, slot, hidden) in &before {
                let entry = app.row.entry(name).expect(name);
                assert_eq!(entry.hidden, *hidden, "{label}: {name} hidden state moved");
                assert!(
                    (entry.slot - *slot).abs() < 0.001,
                    "{label}: {name} slot moved before configure"
                );
            }
            let (w1, h1) = app.layer_specs()[0].wire_size();
            assert_ne!((w0, h0), (w1, h1), "{label}: allocation did not grow");
            bridge.sync(&mut presenter, &app).unwrap();
            assert_eq!(
                presenter.take_configured(),
                vec![(pill, w1, h1)],
                "{label}: expected one pill resize"
            );
            assert_eq!(
                bridge.present_dirty(&mut presenter, &mut app).unwrap(),
                0,
                "{label}: presented before configure"
            );
            for _ in 0..2 {
                t += 16;
                app.tick(t);
                assert!(app.row.has_deferred_reconcile());
                assert!(!app.row.is_animating());
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} appeared before configure"
                    );
                }
                bridge.sync(&mut presenter, &app).unwrap();
                assert!(presenter.take_configured().is_empty());
                assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
            }
            presenter.configure(pill, w1, h1);
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Configure {
                        window: pill,
                        width: w1,
                        height: h1,
                    },
                )
                .unwrap();
            assert!(
                app.row.is_animating(),
                "{label}: restore did not start on configure"
            );
            for name in ["workspaces", "keyboard"] {
                let entry = app.row.entry(name).expect(name);
                assert!(!entry.hidden && entry.suppressed && entry.appear == 0.0);
            }
            let mut saw_glide = false;
            let mut mid_appear = 0usize;
            let mut presented = 0usize;
            let mut last_fingerprints: BTreeMap<&'static str, u64> = BTreeMap::new();
            mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
            for frame in 0..400 {
                bridge.sync(&mut presenter, &app).unwrap();
                if bridge.present_dirty(&mut presenter, &mut app).unwrap() > 0 {
                    presented += 1;
                    let (_, fw, fh, _, _) = presenter.frames.last().cloned().unwrap();
                    assert_eq!(
                        (fw, fh),
                        (w1, h1),
                        "{label}: frame presented at wrong extent"
                    );
                }
                assert_painted_entries_disjoint(&app, &format!("{label} frame {frame}"));
                let workspaces_appear = app.row.entry("workspaces").unwrap().appear;
                if workspaces_appear > 0.001 && workspaces_appear < 0.999 {
                    mid_appear += 1;
                }
                if (app.row.entry("overflow").unwrap().slot - overflow_start).abs() > 0.5
                    && workspaces_appear <= 0.001
                {
                    saw_glide = true;
                }
                if !app.row.is_animating() && !app.row.is_revealing() {
                    break;
                }
                t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
                app.tick(t);
                mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
                assert!(frame < 399, "{label}: restore did not settle");
            }
            assert!(presented >= 2, "{label}: restore frames {presented}");
            assert!(mid_appear >= 2, "{label}: appear frames {mid_appear}");
            assert!(saw_glide, "{label}: new applets appeared before glide");
            for name in ["workspaces", "keyboard"] {
                let entry = app.row.entry(name).expect(name);
                assert!(!entry.hidden && !entry.suppressed, "{label}: {name} hidden");
                assert_eq!(entry.appear, 1.0, "{label}: {name} appear");
            }
            let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
            for entry in app.row.entries() {
                if entry.hidden {
                    continue;
                }
                let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
                assert!(
                    (entry.slot - target).abs() < 0.001,
                    "{label}: {} settled at {} instead of {target}",
                    entry.name,
                    entry.slot
                );
            }
        }
    }

    #[test]
    fn laptop_to_tablet_expanded_waits_for_extent_and_restores_cleanly() {
        for position in ["top-left", "bottom-middle", "top-right"] {
            for collapse_before_configure in [false, true] {
                let label = format!("{position} preconfigure={collapse_before_configure}");
                let mut app = laptop_tablet_frame_app("laptop-tablet-expanded", position);
                let mut t = settle_row_animations(&mut app, 1_000);
                let (mut bridge, mut presenter, pill, w0, h0) = configured_pill_bridge(&mut app);
                app.router.note_geometry_commit(-1_000.0);
                pointer_enter(&mut app, "overflow", t + 100);
                t = settle_row_animations(&mut app, t + 200);
                assert!(app.row.is_revealed(), "{label}: reveal did not open");
                let before: Vec<(String, f64, bool)> = app
                    .row
                    .entries()
                    .iter()
                    .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
                    .collect();
                app.models.tablet = true;
                t += 16;
                app.tick(t);
                assert!(app.row.is_revealed(), "{label}: toggle closed reveal");
                assert!(
                    app.row.has_pending_visible(),
                    "{label}: pending restore missing"
                );
                assert!(
                    !app.row.is_animating(),
                    "{label}: animation started while revealed"
                );
                for (name, slot, hidden) in &before {
                    let entry = app.row.entry(name).expect(name);
                    assert_eq!(entry.hidden, *hidden, "{label}: {name} hidden state moved");
                    assert!(
                        (entry.slot - *slot).abs() < 0.001,
                        "{label}: {name} slot moved while revealed"
                    );
                }
                let (w1, h1) = app.layer_specs()[0].wire_size();
                assert_ne!((w0, h0), (w1, h1), "{label}: allocation did not grow");
                bridge.sync(&mut presenter, &app).unwrap();
                assert_eq!(
                    presenter.take_configured(),
                    vec![(pill, w1, h1)],
                    "{label}: expected one pill resize"
                );
                assert_eq!(
                    bridge.present_dirty(&mut presenter, &mut app).unwrap(),
                    0,
                    "{label}: presented before configure"
                );
                let mut now = t + 100;
                if collapse_before_configure {
                    app.clear_hover_state(now as f64);
                    app.close_overflow_panel(now as f64);
                    for _ in 0..3000 {
                        if app.row.has_deferred_reconcile() {
                            break;
                        }
                        let Some(deadline) = app.next_deadline_ms() else {
                            break;
                        };
                        now = deadline.max(now + 1);
                        app.tick(now);
                    }
                    assert!(
                        app.row.has_deferred_reconcile(),
                        "{label}: collapse did not defer restore animation"
                    );
                    assert!(!app.row.is_animating(), "{label}: restored early");
                    for name in ["workspaces", "keyboard"] {
                        assert!(
                            app.row.entry(name).is_some_and(|entry| entry.hidden),
                            "{label}: {name} appeared before configure"
                        );
                    }
                    presenter.configure(pill, w1, h1);
                    bridge
                        .handle_event(
                            &mut presenter,
                            &mut app,
                            &WindowEvent::Configure {
                                window: pill,
                                width: w1,
                                height: h1,
                            },
                        )
                        .unwrap();
                    assert!(
                        app.row.is_animating(),
                        "{label}: restore did not start on configure"
                    );
                    t = now;
                } else {
                    for _ in 0..2 {
                        t += 16;
                        app.tick(t);
                        assert!(!app.row.is_animating(), "{label}: animated early");
                        for name in ["workspaces", "keyboard"] {
                            assert!(
                                app.row.entry(name).is_some_and(|entry| entry.hidden),
                                "{label}: {name} restored while revealed"
                            );
                        }
                    }
                    presenter.configure(pill, w1, h1);
                    bridge
                        .handle_event(
                            &mut presenter,
                            &mut app,
                            &WindowEvent::Configure {
                                window: pill,
                                width: w1,
                                height: h1,
                            },
                        )
                        .unwrap();
                    assert!(
                        !app.row.is_animating(),
                        "{label}: revealed restore animated"
                    );
                    now = t + 100;
                    app.clear_hover_state(now as f64);
                    app.close_overflow_panel(now as f64);
                    for _ in 0..3000 {
                        if app.row.is_animating()
                            && !app.row.is_revealed()
                            && !app.row.is_revealing()
                        {
                            break;
                        }
                        let Some(deadline) = app.next_deadline_ms() else {
                            break;
                        };
                        now = deadline.max(now + 1);
                        app.tick(now);
                    }
                    assert!(
                        app.row.is_animating(),
                        "{label}: restore did not start after collapse"
                    );
                    t = now;
                }
                let mut mid_appear = 0usize;
                let mut presented = 0usize;
                let mut last_fingerprints: BTreeMap<&'static str, u64> = BTreeMap::new();
                mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
                for frame in 0..500 {
                    bridge.sync(&mut presenter, &app).unwrap();
                    if bridge.present_dirty(&mut presenter, &mut app).unwrap() > 0 {
                        presented += 1;
                        let (_, fw, fh, _, _) = presenter.frames.last().cloned().unwrap();
                        assert_eq!((fw, fh), (w1, h1), "{label}: restore frame at wrong extent");
                    }
                    assert_painted_entries_disjoint(
                        &app,
                        &format!("{label} restore frame {frame}"),
                    );
                    let workspaces_appear = app.row.entry("workspaces").unwrap().appear;
                    if workspaces_appear > 0.001 && workspaces_appear < 0.999 {
                        mid_appear += 1;
                    }
                    if !app.row.is_revealing() && !app.row.is_animating() && !app.row.is_revealed()
                    {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    t = deadline.max(t + 1);
                    app.tick(t);
                    mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
                    assert!(frame < 499, "{label}: restore did not settle");
                }
                assert!(presented >= 2, "{label}: restore frames {presented}");
                assert!(mid_appear >= 2, "{label}: appear frames {mid_appear}");
                for name in ["workspaces", "keyboard"] {
                    let entry = app.row.entry(name).expect(name);
                    assert!(!entry.hidden && !entry.suppressed, "{label}: {name} hidden");
                    assert_eq!(entry.appear, 1.0, "{label}: {name} appear");
                }
                let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
                for entry in app.row.entries() {
                    if entry.hidden {
                        continue;
                    }
                    let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
                    assert!(
                        (entry.slot - target).abs() < 0.001,
                        "{label}: {} settled at {} instead of {target}",
                        entry.name,
                        entry.slot
                    );
                }
            }
        }
    }

    #[test]
    fn touch_tablet_deferred_overflow_collapses_and_shrinks_band() {
        for mode in [OverflowMode::Auto, OverflowMode::Hide] {
            let label = format!("touch {mode:?}");
            let mode_step = match mode {
                OverflowMode::Hide => 0.0,
                OverflowMode::Show => 1.0,
                OverflowMode::Auto => 2.0,
            };
            let mut app = overflow_dock_app("touch-tablet-shrink", "top-middle", mode);
            app.models.tablet_seeded = true;
            app.models.tablet = true;
            app.sync_model_visibility();
            let mut now = settle_row_animations(&mut app, 1_000);
            let (ox, oy) = point_for(&app, "overflow");
            send_touch(&mut app, TouchPhase::Down, ox, oy, now + 100);
            send_touch(&mut app, TouchPhase::Up, ox, oy, now + 110);
            assert!(
                app.row.is_overflow_panel_open(),
                "{label}: touch did not open overflow"
            );
            now = settle_row_animations(&mut app, now + 200);
            assert!(app.row.is_revealed(), "{label}: overflow not revealed");
            let before_spec = app.layer_specs()[0].clone();
            let before_alloc = app
                .row
                .allocation_band(app.typed_config.layout.icon_size)
                .unwrap();
            let before_width = (before_alloc.1 - before_alloc.0).round() as u32;
            let before_revision = app.bindings_revision;
            let before_fingerprints = app.scene_window_fingerprints();

            app.models.tablet = false;
            app.sync_model_visibility();
            now += 100;
            app.tick(now);
            assert!(
                app.row.is_revealed(),
                "{label}: tablet change collapsed reveal"
            );
            for name in ["workspaces", "keyboard"] {
                assert!(
                    app.row.entry(name).is_some_and(|entry| !entry.hidden),
                    "{label}: {name} vanished before overflow collapse"
                );
            }
            assert_eq!(app.layer_specs()[0].wire_size(), before_spec.wire_size());
            assert_eq!(app.layer_specs()[0].margins, before_spec.margins);

            let (sx, sy) = step_point(&app, "overflow", mode_step);
            let tap_ms = now + 100;
            send_touch(&mut app, TouchPhase::Down, sx, sy, tap_ms);
            send_touch(&mut app, TouchPhase::Motion, sx + 1.0, sy, tap_ms + 5);
            send_touch(&mut app, TouchPhase::Up, sx + 1.0, sy, tap_ms + 10);
            assert!(
                app.row.is_overflow_panel_open(),
                "{label}: tap closed panel"
            );
            let touch_close_ms = app.typed_config.timing.touch_close_ms as u64;
            assert_eq!(
                app.panel_auto_close.deadline_ms(),
                Some((tap_ms + 10 + touch_close_ms) as f64),
                "{label}: touch tap did not rearm the close timeout"
            );
            assert!(!app.panel_auto_close.touch_held());
            now = tap_ms + 10;
            let timer_ms = now + touch_close_ms;
            app.tick(timer_ms - 1);
            assert!(
                app.row.is_overflow_panel_open(),
                "{label}: closed before touch timeout"
            );
            app.tick(timer_ms);
            let grace = app.typed_config.timing.leave_grace.ceil() as u64;
            now = timer_ms + grace;
            app.tick(now);
            assert!(
                app.live.panel.closing,
                "{label}: touch timeout did not start panel close"
            );
            assert_eq!(
                app.row.entry("workspaces").map(|entry| entry.hidden),
                Some(false)
            );
            // Touch motion while the panel is closing must not reopen it as a
            // pointer-origin panel without an auto-close timer.
            let (cx, cy) = step_point(&app, "overflow", mode_step);
            app.handle_window_event(
                &WindowEvent::Touch {
                    window: WindowId(1),
                    phase: TouchPhase::Motion,
                    id: 1,
                    x: cx,
                    y: cy,
                },
                now + 10,
            );
            now += 10;
            let mut collapsed = false;
            for _ in 0..2000 {
                if !app.row.is_revealed()
                    && !app.row.is_revealing()
                    && !app.row.is_animating()
                    && !app.row.is_overflow_panel_open()
                    && !app.live.panel_open("overflow")
                    && app.live.panel.name.is_none()
                {
                    collapsed = true;
                    break;
                }
                let Some(deadline) = app.next_deadline_ms() else {
                    break;
                };
                now = deadline.max(now + 1);
                app.tick(now);
                if now > timer_ms + 20_000 {
                    break;
                }
            }
            assert!(
                collapsed,
                "{label}: touch overflow stuck expanded revealed={} panel_open={} live={:?} auto_dl={:?} holds={:?} cursor={:?}",
                app.row.is_revealed(),
                app.row.is_overflow_panel_open(),
                app.live.panel.name,
                app.panel_auto_close.deadline_ms(),
                app.touch_holds,
                app.row.cursor_inside()
            );
            assert!(!app.row.is_revealed(), "{label}: row stayed expanded");
            for name in ["workspaces", "keyboard"] {
                assert!(
                    app.row.entry(name).is_some_and(|entry| entry.hidden),
                    "{label}: {name} not removed after collapse"
                );
            }
            let after_alloc = app
                .row
                .allocation_band(app.typed_config.layout.icon_size)
                .unwrap();
            let after_width = (after_alloc.1 - after_alloc.0).round() as u32;
            let min_delta = (2.0
                * (app.typed_config.layout.icon_size + app.typed_config.layout.spacing))
                .round() as u32;
            assert!(
                before_width >= after_width + min_delta,
                "{label}: allocation width {before_width} -> {after_width}, expected at least {min_delta} shrink"
            );
            assert_eq!(app.layer_specs()[0].wire_size().0, after_width);
            assert_eq!(app.router.band_len.round() as u32, after_width);
            assert_ne!(app.bindings_revision, before_revision);
            assert_ne!(
                app.scene_window_fingerprints(),
                before_fingerprints,
                "{label}: window fingerprints did not recompute after shrink"
            );
            assert!(
                app.layer_specs()[0].wire_size() != before_spec.wire_size()
                    || app.layer_specs()[0].margins != before_spec.margins,
                "{label}: layer geometry did not recompute after shrink"
            );
            assert!(app.touch_holds.is_empty());
        }
    }

    fn overflow_dock_app(name: &str, position: &str, mode: OverflowMode) -> DockApp {
        let mut app = app(name);
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(mode);
        app.commit_position(position);
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        app
    }

    fn settle_overflow_dock(app: &mut DockApp, mut t: u64, label: &str) {
        for _ in 0..2000 {
            let active = app.row.is_overflow_panel_open()
                || app.live.panel_open("overflow")
                || app.live.panel.name.is_some()
                || app.row.is_revealed()
                || app.row.is_revealing()
                || app.row.is_animating()
                || app.row.has_collapse_deadline();
            if !active {
                return;
            }
            let deadline = app.next_deadline_ms().expect("pending dock deadline");
            t = deadline.max(t + 1);
            assert!(t < 20_000, "{label}: still active at t={t}");
            app.tick(t);
        }
        panic!("{label}: overflow dock did not settle");
    }

    fn settle_overflow_caret(app: &mut DockApp, mut t: u64, label: &str) -> u64 {
        for _ in 0..4000 {
            let active = app.row.is_overflow_panel_open()
                || app.live.panel_open("overflow")
                || app.live.panel.name.is_some()
                || app.row.is_revealed()
                || app.row.is_revealing()
                || app.row.is_animating()
                || app.row.has_collapse_deadline();
            if !active {
                if !app.clock_timeline.reappear_pending() {
                    let deadline = app.next_deadline_ms().expect("clock tick deadline");
                    t = deadline.max(t + 1);
                    app.tick(t);
                }
                return t;
            }
            let deadline = app.next_deadline_ms().expect("pending dock deadline");
            t = deadline.max(t + 1);
            assert!(t < 120_000, "{label}: still active at t={t}");
            app.tick(t);
        }
        panic!("{label}: overflow dock did not settle");
    }

    fn advance_overflow_clock_reappear(app: &mut DockApp, mut t: u64) -> u64 {
        let target = t
            + app.typed_config.appearance.clock.reappear_ms.ceil() as u64
            + app.typed_config.timing.pill_anim.ceil() as u64
            + 100;
        while t < target {
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            t = deadline.max(t + 1).min(target);
            app.tick(t);
        }
        t
    }

    #[test]
    fn overflow_caret_display_pointer_open_and_close_rearms_clock() {
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            let label = format!("pointer {mode:?}");
            let mut app = overflow_dock_app("overflow-caret-pointer", "top-right", mode);
            pointer_enter(&mut app, "overflow", 1_100);
            app.tick(1_400);
            assert!(app.row.is_overflow_panel_open(), "{label}: first open");
            pointer_leave(&mut app, 1_500);
            let t = settle_overflow_caret(&mut app, 1_500, &label);
            assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");
            assert!(
                app.clock_timeline.reappear_pending(),
                "{label}: first reappear"
            );

            let caret_ms = t + 200;
            pointer_enter(&mut app, "overflow", caret_ms);
            assert!(app.row.is_overflow_panel_open(), "{label}: reopen");
            assert!(app.clock.cursor_in_overflow, "{label}: overflow hovered");
            app.handle_window_event(
                &WindowEvent::Key {
                    window: WindowId(1),
                    keycode: 0,
                    keysym: Some(0xff1b),
                    utf8: None,
                    pressed: true,
                    modifiers: Default::default(),
                },
                caret_ms + 100,
            );
            app.tick(caret_ms + 100);
            let t = settle_overflow_caret(&mut app, caret_ms + 100, &label);
            assert!(!app.row.is_revealed(), "{label}: collapsed");
            assert!(!app.clock.panel_toggled, "{label}: panel flag");
            assert!(
                !app.clock.cursor_in_overflow,
                "{label}: stale overflow hover after close"
            );
            assert!(
                app.clock_timeline.reappear_pending(),
                "{label}: clock reappear did not rearm"
            );
            let later = advance_overflow_clock_reappear(&mut app, t);
            assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
            assert!(!app.clock_timeline.reappear_pending(), "{label}: pending");
            assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
            assert!(app.clock_deadline_ms.is_some(), "{label}: clock tick");
        }
    }

    #[test]
    fn overflow_caret_display_touch_open_auto_close_rearms_clock() {
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            let label = format!("touch {mode:?}");
            let mut app = overflow_dock_app("overflow-caret-touch", "top-right", mode);
            pointer_enter(&mut app, "overflow", 1_100);
            app.tick(1_400);
            pointer_leave(&mut app, 1_500);
            let t = settle_overflow_caret(&mut app, 1_500, &label);
            assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");
            assert!(
                app.clock_timeline.reappear_pending(),
                "{label}: first reappear"
            );

            let (x, y) = point_for(&app, "overflow");
            let touch_ms = t + 200;
            send_touch(&mut app, TouchPhase::Down, x, y, touch_ms);
            send_touch(&mut app, TouchPhase::Up, x, y, touch_ms + 10);
            assert!(app.row.is_overflow_panel_open(), "{label}: touch reopen");
            let t = settle_overflow_caret(&mut app, touch_ms + 10, &label);
            assert!(!app.row.is_overflow_panel_open(), "{label}: auto closed");
            assert!(!app.row.is_revealed(), "{label}: collapsed");
            assert!(!app.clock.cursor_in_overflow, "{label}: no hover flag");
            assert!(
                app.clock_timeline.reappear_pending(),
                "{label}: clock reappear did not rearm"
            );
            let later = advance_overflow_clock_reappear(&mut app, t);
            assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
            assert!(!app.clock_timeline.reappear_pending(), "{label}: pending");
            assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
            assert!(app.clock_deadline_ms.is_some(), "{label}: clock tick");
        }
    }

    #[test]
    fn overflow_caret_display_hidden_applet_hover_then_escape_rearms_clock() {
        for mode in [OverflowMode::Auto, OverflowMode::Hide] {
            for position in ["top-middle", "top-left"] {
                let label = format!("{position} {mode:?}");
                let mut app = overflow_dock_app("overflow-caret-hidden", position, mode);
                pointer_enter(&mut app, "overflow", 1_100);
                app.tick(1_400);
                pointer_leave(&mut app, 1_500);
                let t = settle_overflow_caret(&mut app, 1_500, &label);
                assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");

                let caret_ms = t + 200;
                pointer_enter(&mut app, "overflow", caret_ms);
                assert!(app.row.is_overflow_panel_open(), "{label}: reopen");
                let mut move_ms = caret_ms + 1;
                for _ in 0..200 {
                    if !app.row.is_revealing() && !app.row.is_animating() {
                        break;
                    }
                    let deadline = app.next_deadline_ms().expect("reveal deadline");
                    move_ms = deadline.max(move_ms + 1);
                    app.tick(move_ms);
                }
                let (vx, vy) = point_for(&app, "volume");
                move_ms += 10;
                send_pointer(&mut app, PointerKind::Motion, vx, vy, move_ms);
                app.tick(move_ms + 100);
                let close_ms = move_ms + 200;
                assert!(
                    app.row.cursor_inside().contains("volume")
                        || app.panel_hub.current() == Some("volume"),
                    "{label}: hidden applet hover state not entered: cursor={:?} hub={:?}",
                    app.row.cursor_inside(),
                    app.panel_hub.current()
                );
                app.handle_window_event(
                    &WindowEvent::Key {
                        window: WindowId(1),
                        keycode: 0,
                        keysym: Some(0xff1b),
                        utf8: None,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                    close_ms,
                );
                app.tick(close_ms);
                let t2 = settle_overflow_caret(&mut app, close_ms, &label);
                assert!(!app.row.is_revealed(), "{label}: reveal stuck after escape");
                assert!(
                    app.row.cursor_inside().is_empty(),
                    "{label}: stale row cursor keeper {:?}",
                    app.row.cursor_inside()
                );
                assert!(
                    !app.clock.cursor_in_overflow,
                    "{label}: stale overflow hover"
                );
                assert!(
                    app.clock_timeline.reappear_pending(),
                    "{label}: clock reappear did not rearm after hidden applet close"
                );
                let later = advance_overflow_clock_reappear(&mut app, t2);
                assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
                assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
            }
        }
    }

    #[test]
    fn overflow_caret_display_touch_motion_does_not_park_clock_hover() {
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            let label = format!("touch-motion {mode:?}");
            let mut app = overflow_dock_app("overflow-caret-touch-motion", "top-middle", mode);
            pointer_enter(&mut app, "overflow", 1_100);
            app.tick(1_400);
            pointer_leave(&mut app, 1_500);
            let t = settle_overflow_caret(&mut app, 1_500, &label);
            assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");

            let (x, y) = point_for(&app, "overflow");
            let touch_ms = t + 200;
            send_touch(&mut app, TouchPhase::Down, x, y, touch_ms);
            send_touch(&mut app, TouchPhase::Motion, x + 2.0, y, touch_ms + 5);
            send_touch(&mut app, TouchPhase::Up, x + 2.0, y, touch_ms + 10);
            assert!(app.row.is_overflow_panel_open(), "{label}: touch reopen");
            assert!(
                !app.clock.cursor_in_overflow,
                "{label}: touch motion parked overflow clock hover"
            );
            assert!(
                !app.row.cursor_inside().contains("overflow"),
                "{label}: touch motion parked row cursor keeper"
            );
            let t = settle_overflow_caret(&mut app, touch_ms + 10, &label);
            assert!(!app.row.is_overflow_panel_open(), "{label}: auto closed");
            assert!(!app.row.is_revealed(), "{label}: collapsed");
            assert!(
                app.clock_timeline.reappear_pending(),
                "{label}: clock reappear did not rearm after touch motion"
            );
            let later = advance_overflow_clock_reappear(&mut app, t);
            assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
            assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
            assert!(app.clock_deadline_ms.is_some(), "{label}: clock tick");
        }
    }

    #[test]
    fn touch_hold_keeps_overflow_and_panels_open_past_auto_close_timeout() {
        let touch_close_ms = app("touch-hold-overflow")
            .typed_config
            .timing
            .touch_close_ms as u64;
        let mut app = overflow_dock_app("touch-hold-overflow", "top-middle", OverflowMode::Auto);
        let (x, y) = point_for(&app, "overflow");
        send_touch(&mut app, TouchPhase::Down, x, y, 1_100);
        assert!(app.panel_auto_close.touch_held());
        assert_eq!(app.panel_auto_close.deadline_ms(), None);
        let hold_ms = 1_100 + touch_close_ms + 1_000;
        app.tick(hold_ms);
        assert!(app.row.is_overflow_panel_open(), "held overflow closed");
        assert!(
            app.live.panel_open("overflow"),
            "held overflow panel closed"
        );
        assert!(!app.live.panel.closing);
        let release_ms = hold_ms + 100;
        send_touch(&mut app, TouchPhase::Up, x, y, release_ms);
        assert!(!app.panel_auto_close.touch_held());
        assert_eq!(
            app.panel_auto_close.deadline_ms(),
            Some((release_ms + touch_close_ms) as f64)
        );
        let deadline = release_ms + touch_close_ms;
        app.tick(deadline - 1);
        assert!(
            app.row.is_overflow_panel_open(),
            "released overflow closed early"
        );
        let mut now = deadline;
        for _ in 0..200 {
            if !app.row.is_overflow_panel_open() && !app.row.is_revealed() {
                break;
            }
            let next = app.next_deadline_ms().expect("overflow close deadline");
            now = next.max(now + 1);
            app.tick(now);
        }
        assert!(
            !app.row.is_overflow_panel_open(),
            "released overflow stayed open"
        );
        assert!(!app.row.is_revealed(), "released overflow stayed revealed");

        let mut app = volume_app("touch-hold-volume");
        app.set_screen_size(1440.0, 900.0);
        app.commit_position("top-middle");
        app.sync_model_visibility();
        app.tick(1_000);
        let (vx, vy) = point_for(&app, "volume");
        send_touch(&mut app, TouchPhase::Down, vx, vy, 1_100);
        send_touch(&mut app, TouchPhase::Up, vx, vy, 1_100);
        assert_eq!(app.panel_hub.current(), Some("volume"));
        send_touch(&mut app, TouchPhase::Down, vx, vy, 1_200);
        assert!(
            app.models.pointer_drag.is_some(),
            "panel hold drag was not captured"
        );
        assert!(app.panel_auto_close.touch_held());
        let hold_ms = 1_200 + touch_close_ms + 1_000;
        app.tick(hold_ms);
        assert_eq!(app.panel_hub.current(), Some("volume"), "held panel closed");
        assert!(app.live.panel_open("volume"), "held panel animation closed");
        assert!(!app.live.panel.closing);
        let release_ms = hold_ms + 100;
        send_touch(&mut app, TouchPhase::Up, vx, vy, release_ms);
        assert!(app.models.pointer_drag.is_none());
        assert!(!app.panel_auto_close.touch_held());
        assert_eq!(
            app.panel_auto_close.deadline_ms(),
            Some((release_ms + touch_close_ms) as f64)
        );
        let deadline = release_ms + touch_close_ms;
        app.tick(deadline - 1);
        assert_eq!(
            app.panel_hub.current(),
            Some("volume"),
            "released panel closed early"
        );
        let mut now = deadline;
        for _ in 0..200 {
            if !app.panel_hub.is_open() && !app.live.panel_open("volume") {
                break;
            }
            let next = app.next_deadline_ms().expect("panel close deadline");
            now = next.max(now + 1);
            app.tick(now);
        }
        assert!(!app.panel_hub.is_open(), "released panel stayed open");
    }

    #[test]
    fn touch_open_overflow_auto_closes_across_positions_and_overflow_modes() {
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            for position in crate::layout::POSITIONS {
                let label = format!("{position} {mode:?}");
                let mut app = overflow_dock_app("overflow-touch-close", position, mode);
                let resting = app.layer_specs()[0].clone();
                let (x, y) = point_for(&app, "overflow");
                send_touch(&mut app, TouchPhase::Down, x, y, 1_100);
                send_touch(&mut app, TouchPhase::Up, x, y, 1_110);
                assert!(
                    app.row.is_overflow_panel_open(),
                    "{label}: touch did not open overflow"
                );
                assert_eq!(
                    app.panel_auto_close.timer_delay_ms(),
                    Some(app.typed_config.timing.touch_close_ms),
                    "{label}: touch timer not armed"
                );
                assert_eq!(app.panel_auto_close.deadline_ms(), Some(6_110.0));
                settle_overflow_dock(&mut app, 1_110, &label);
                assert!(
                    !app.row.is_overflow_panel_open(),
                    "{label}: overflow panel stayed open"
                );
                assert!(
                    !app.live.panel_open("overflow"),
                    "{label}: overflow live panel stayed open"
                );
                assert!(
                    !app.row.is_revealed() && !app.row.is_revealing(),
                    "{label}: overflow band stayed revealed"
                );
                assert_eq!(app.panel_auto_close.deadline_ms(), None);
                assert_eq!(app.panel_auto_close.timer_delay_ms(), None);
                assert_eq!(
                    app.layer_specs()[0].wire_size(),
                    resting.wire_size(),
                    "{label}: band extent did not settle"
                );
                assert_eq!(
                    app.layer_specs()[0].margins,
                    resting.margins,
                    "{label}: band margins did not settle"
                );
            }
        }
    }

    #[test]
    fn touch_open_hidden_applet_panel_after_overflow_closes_and_collapses_band() {
        for mode in [OverflowMode::Auto, OverflowMode::Hide] {
            for position in crate::layout::POSITIONS {
                let label = format!("{position} {mode:?}");
                let mut app = overflow_dock_app("hidden-applet-touch-close", position, mode);
                let resting = app.layer_specs()[0].clone();
                let (ox, oy) = point_for(&app, "overflow");
                send_touch(&mut app, TouchPhase::Down, ox, oy, 1_100);
                send_touch(&mut app, TouchPhase::Up, ox, oy, 1_110);
                let mut t = 1_110;
                for _ in 0..300 {
                    if !app.row.is_revealing() && !app.live.panel.is_animating() {
                        break;
                    }
                    t = app.next_deadline_ms().expect("reveal deadline").max(t + 1);
                    app.tick(t);
                }
                assert!(
                    !app.row.is_revealing(),
                    "{label}: overflow reveal did not settle"
                );
                let (x, y) = point_for(&app, "volume");
                t += 10;
                send_touch(&mut app, TouchPhase::Down, x, y, t);
                send_touch(&mut app, TouchPhase::Up, x, y, t + 10);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("volume"),
                    "{label}: hidden applet panel did not open"
                );
                assert_eq!(
                    app.panel_auto_close.timer_delay_ms(),
                    Some(app.typed_config.timing.touch_close_ms),
                    "{label}: hidden panel touch timer not armed"
                );
                settle_overflow_dock(&mut app, t + 10, &label);
                assert!(
                    !app.panel_hub.is_open(),
                    "{label}: hidden applet panel stayed open"
                );
                assert!(
                    !app.row.is_overflow_panel_open(),
                    "{label}: overflow panel stayed open"
                );
                assert!(
                    !app.row.is_revealed() && !app.row.is_revealing(),
                    "{label}: overflow band stayed revealed"
                );
                assert_eq!(app.layer_specs()[0].wire_size(), resting.wire_size());
                assert_eq!(app.layer_specs()[0].margins, resting.margins);
            }
        }
    }

    #[test]
    fn pointer_open_overflow_auto_closes_after_leave_in_every_mode_and_position() {
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            for position in crate::layout::POSITIONS {
                let label = format!("{position} {mode:?}");
                let mut app = overflow_dock_app("overflow-pointer-close", position, mode);
                let resting = app.layer_specs()[0].clone();
                pointer_enter(&mut app, "overflow", 1_100);
                app.tick(1_400);
                assert!(
                    app.row.is_overflow_panel_open(),
                    "{label}: pointer did not open overflow"
                );
                assert_eq!(app.panel_auto_close.deadline_ms(), None);
                pointer_leave(&mut app, 1_500);
                settle_overflow_dock(&mut app, 1_500, &label);
                assert!(
                    !app.row.is_overflow_panel_open(),
                    "{label}: overflow pointer panel stayed open"
                );
                assert!(!app.live.panel_open("overflow"));
                assert!(!app.row.is_revealed() && !app.row.is_revealing());
                assert_eq!(app.layer_specs()[0].wire_size(), resting.wire_size());
                assert_eq!(app.layer_specs()[0].margins, resting.margins);
            }
        }
    }

    #[test]
    fn volume_and_brightness_panels_click_and_drag_commit_values() {
        let mut app = volume_app("volume-control");
        set_volume(&mut app, 50.0, false, SpeakerKind::Speaker, 0.0);
        app.apply_brightness_screen(50.0, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, "volume", 1000);
        app.tick(1300);
        assert_eq!(app.panel_hub.current(), Some("volume"));
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = control_backend(&calls);

        let (x, y) = continuous_point(&app, "volume", 80.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1410,
        );
        assert_eq!(app.panel_hub.current(), Some("volume"));
        assert!(app.row.entry("volume").unwrap().panel_open);
        let entries = calls.lock().unwrap().clone();
        assert!(
            entries.iter().any(|call| call["domain"] == "volume"
                && call["member"] == "setVolume"
                && call["args"][0] == 80.0),
            "{entries:?}"
        );
        assert_eq!(app.live.applet("volume").unwrap().target, 80.0);

        calls.lock().unwrap().clear();
        let (sx, sy) = continuous_point(&app, "volume", 80.0);
        let (ex, ey) = continuous_point(&app, "volume", 65.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            sx,
            sy,
            1500,
        );
        send_pointer(&mut app, PointerKind::Motion, ex, ey, 1510);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            ex,
            ey,
            1520,
        );
        assert_eq!(app.panel_hub.current(), Some("volume"));
        let entries = calls.lock().unwrap().clone();
        assert!(
            entries.iter().any(|call| call["domain"] == "volume"
                && call["member"] == "setVolume"
                && call["args"][0] == 65.0),
            "{entries:?}"
        );

        pointer_leave(&mut app, 1600);
        app.tick(2200);
        app.tick(2600);
        pointer_enter(&mut app, "brightness", 3000);
        app.tick(3300);
        assert_eq!(app.panel_hub.current(), Some("brightness"));
        calls.lock().unwrap().clear();
        let (x, y) = continuous_point(&app, "brightness", 72.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            3400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            3410,
        );
        assert_eq!(app.panel_hub.current(), Some("brightness"));
        let entries = calls.lock().unwrap().clone();
        assert!(
            entries.iter().any(|call| call["domain"] == "brightness"
                && call["member"] == "setScreenBrightness"
                && call["args"][0] == 72.0),
            "{entries:?}"
        );
    }

    fn open_control_panel(
        name: &str,
        value: f64,
    ) -> (
        DockApp,
        std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    ) {
        let mut app = volume_app(&format!("control-{name}"));
        set_volume(&mut app, 50.0, false, SpeakerKind::Speaker, 0.0);
        app.apply_brightness_screen(50.0, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, name, 1000);
        app.tick(1300);
        assert_eq!(app.panel_hub.current(), Some(name));
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = control_backend(&calls);
        let (x, y) = continuous_point(&app, name, value);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1400,
        );
        (app, calls)
    }

    #[test]
    fn volume_and_brightness_drags_render_fractional_sliders_with_step_readouts() {
        for name in ["volume", "brightness"] {
            let (mut app, calls) = open_control_panel(name, 50.0);
            let mut frames = Vec::new();
            for (index, value) in [55.1, 55.4, 55.7].into_iter().enumerate() {
                let (x, y) = continuous_point(&app, name, value);
                send_pointer(&mut app, PointerKind::Motion, x, y, 1440 + index as u64);
                let applet = app.live.applet(name).unwrap();
                assert!(applet.dragging, "{name} drag flag");
                assert!(
                    (applet.display - value).abs() < 0.02,
                    "{name} display {} != {value}",
                    applet.display
                );
                assert_eq!(applet.target, value.round());
                let sample = app.samples.get(name).unwrap().live.clone().unwrap();
                assert!(sample.dragging);
                assert!((sample.value - value).abs() < 0.02);
                let readout = if name == "volume" {
                    tinshell_applets::applets::volume::format_volume_readout(sample.value)
                } else {
                    tinshell_applets::applets::brightness::format_brightness_readout(sample.value)
                };
                assert_eq!(readout, format!("{}", value.round() as i64));
                let (width, height) = app.layer_specs()[0].wire_size();
                let mut surface = app.render_window("pill", width, height, 1.0).unwrap();
                frames.push(surface.data().unwrap().to_vec());
            }
            assert_ne!(
                frames[0], frames[1],
                "{name} fill/icon geometry must move fractionally within one step"
            );
            let (mx, my) = continuous_point(&app, name, 55.4);
            send_pointer(&mut app, PointerKind::Motion, mx, my, 1450);
            match name {
                "volume" => app.apply_volume_state(
                    &VolumeState {
                        available: true,
                        volume: 55.0,
                        muted: false,
                        kind: SpeakerKind::Speaker,
                    },
                    1451.0,
                ),
                _ => app.apply_brightness_screen(55.0, 1451.0),
            }
            app.tick(1451);
            let applet = app.live.applet(name).unwrap();
            assert!(
                (applet.display - 55.4).abs() < 0.02,
                "{name} reading echo moved the drag display to {}",
                applet.display
            );
            let (fx, fy) = continuous_point(&app, name, 55.7);
            send_pointer(&mut app, PointerKind::Motion, fx, fy, 1455);
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                fx,
                fy,
                1460,
            );
            let entries = calls.lock().unwrap().clone();
            let last_call = entries.last().expect("release commit");
            assert_eq!(last_call["args"][0], serde_json::json!(56.0));
            for call in &entries {
                assert_eq!(call["args"][0].as_f64().unwrap().fract(), 0.0);
            }
            assert!(!app.live.applet(name).unwrap().dragging);
        }
    }

    #[test]
    fn rapid_volume_drag_updates_display_and_commits_only_final_value() {
        let (mut app, calls) = open_control_panel("volume", 50.0);
        let mut previous = app.live.applet("volume").unwrap().display;
        let mut last = (0.0, 0.0);
        for step in 0..200u64 {
            let value = 20.0 + step as f64 * 0.2;
            let (x, y) = continuous_point(&app, "volume", value);
            send_pointer(&mut app, PointerKind::Motion, x, y, 1410 + step);
            let applet = app.live.applet("volume").unwrap();
            assert_ne!(applet.display, previous, "display stalled at step {step}");
            assert!(
                (applet.display - value).abs() < 0.01,
                "display {} != {value} at step {step}",
                applet.display
            );
            assert_eq!(applet.target, value.round());
            previous = applet.display;
            last = (x, y);
        }
        assert!(
            calls.lock().unwrap().is_empty(),
            "motion committed synchronously: {:?}",
            calls.lock().unwrap()
        );
        assert_eq!(app.live_commits.pending_len(), 1);
        assert_eq!(app.live_commits.awaiting_len(), 1);
        let target = app.live.applet("volume").unwrap().target;
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            last.0,
            last.1,
            2000,
        );
        let entries = calls.lock().unwrap().clone();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0]["domain"], "volume");
        assert_eq!(entries[0]["member"], "setVolume");
        assert_eq!(entries[0]["args"][0], serde_json::json!(target));
        assert_eq!(app.live_commits.pending_len(), 0);
        assert_eq!(app.live_commits.awaiting_len(), 1);
    }

    #[test]
    fn battery_and_workspaces_drags_move_display_continuously_between_steps() {
        for (name, step, start, end, expected) in [
            ("battery", 5.0, 80.0, 63.2, 65.0),
            ("workspaces", 10.0, 10.0, 33.2, 30.0),
        ] {
            let mut app = volume_app(&format!("slider-{name}"));
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            app.backend = slider_backend(&calls, 80.0, 2);
            app.models.tablet = true;
            app.models.tablet_seeded = true;
            app.apply_overflow_mode(OverflowMode::Show);
            app.sync_model_visibility();
            app.refresh_all_models(1_000);
            app.schedule_all_polls(0);
            app.tick(1_000);
            app.open_panel_from_route(name, PanelOrigin::Pointer, 1_100.0, false);
            app.tick(1_300);
            assert!(app.row.entry(name).unwrap().panel_open);
            let (sx, sy) = continuous_point(&app, name, start);
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                sx,
                sy,
                1_400,
            );
            let first = if end < start {
                start - 5.0
            } else {
                start + 5.0
            };
            let (bx, by) = continuous_point(&app, name, first);
            send_pointer(&mut app, PointerKind::Motion, bx, by, 1_401);
            let (mut display, _) = rendered_slider_value(&app, name);
            for step_index in 0..12u64 {
                let value = first + (end - first) * (step_index as f64 + 1.0) / 12.0;
                let (x, y) = continuous_point(&app, name, value);
                send_pointer(&mut app, PointerKind::Motion, x, y, 1_402 + step_index * 80);
                app.tick(1_407 + step_index * 80);
                let (sample, target) = rendered_slider_value(&app, name);
                if step_index > 0 {
                    assert!(
                        (sample - display).abs() > 0.05,
                        "{name} display stalled at {sample} after {display}"
                    );
                }
                assert!(
                    (sample - value).abs() < 0.1,
                    "{name} display {sample} != {value}"
                );
                assert_eq!(target % step, 0.0);
                display = sample;
            }
            assert!(
                (display - end).abs() < 0.1,
                "{name} display drifted to {display} instead of {end}"
            );
            let (last_x, last_y) = continuous_point(&app, name, end);
            send_pointer(&mut app, PointerKind::Motion, last_x, last_y, 2_400);
            let target = send_release(&mut app, last_x, last_y, 2_410, name);
            assert_eq!(target, expected);
            let entries = calls.lock().unwrap().clone();
            match name {
                "battery" => {
                    assert!(entries.iter().any(|call| call["domain"] == "fs"
                        && call["member"] == "writeFileAsync"
                        && call["args"][1] == "65"));
                    assert!(entries.iter().any(|call| call["domain"] == "battery"
                        && call["member"] == "chargeThresholdStore.set"
                        && call["args"][1] == 65));
                }
                "workspaces" => {
                    assert!(entries.iter().any(|call| call["domain"] == "workspaces"
                        && call["member"] == "jumpToWorkspace"
                        && call["args"][0] == 4));
                }
                _ => {}
            }
        }
    }

    struct SliderFake {
        name: &'static str,
        cap: f64,
        active: i64,
        calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }

    impl tinshell_applets::domains::Domain for SliderFake {
        fn name(&self) -> &'static str {
            self.name
        }

        fn members(&self) -> &'static [&'static str] {
            match self.name {
                "battery" => &[
                    "batteryState",
                    "chargeThresholdStore.get",
                    "chargeThresholdStore.set",
                ],
                "workspaces" => &["fetchWorkspaceState", "jumpToWorkspace"],
                _ => &["readFileAsync", "writeFileAsync"],
            }
        }

        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            let arg = args.first().cloned().unwrap_or(serde_json::Value::Null);
            if member == "writeFileAsync"
                || member == "chargeThresholdStore.set"
                || member == "jumpToWorkspace"
            {
                self.calls.lock().unwrap().push(serde_json::json!({
                    "domain": self.name,
                    "member": member,
                    "args": args,
                }));
            }
            if ((self.name == "battery" && member == "chargeThresholdStore.set")
                || (self.name == "fs" && member == "writeFileAsync"))
                && let Some(next) = args.get(1).and_then(|value| {
                    value
                        .as_f64()
                        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                })
            {
                self.cap = next;
            }
            match (self.name, member) {
                ("battery", "batteryState") => Ok(serde_json::json!({
                    "percentage": 80,
                    "wattage": null,
                    "status": "Discharging"
                })),
                ("battery", "chargeThresholdStore.get") => Ok(serde_json::json!(self.cap)),
                ("battery", "chargeThresholdStore.set") => Ok(serde_json::json!(true)),
                ("workspaces", "fetchWorkspaceState") => {
                    Ok(serde_json::json!({"event": [{"active": self.active}]}))
                }
                ("workspaces", "jumpToWorkspace") => Ok(serde_json::Value::Null),
                ("fs", "readFileAsync") => Ok(serde_json::json!(format!("{}", self.cap))),
                ("fs", "writeFileAsync") => Ok(serde_json::json!(true)),
                _ => {
                    let _ = arg;
                    Ok(serde_json::Value::Null)
                }
            }
        }
    }

    fn slider_backend(
        calls: &std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        cap: f64,
        active: i64,
    ) -> tinshell_applets::Backend {
        let mut backend = tinshell_applets::Backend::empty();
        for name in ["battery", "workspaces", "fs"] {
            backend.register_domain(Box::new(SliderFake {
                name,
                cap,
                active,
                calls: calls.clone(),
            }));
        }
        backend
    }

    fn rendered_slider_value(app: &DockApp, name: &str) -> (f64, f64) {
        match name {
            "battery" => {
                let Some(crate::render::LiveVisual::Battery(sample)) = app
                    .samples
                    .get(name)
                    .and_then(|sample| sample.visual.as_ref())
                else {
                    panic!("missing battery sample");
                };
                (sample.value, app.models.battery.slider.target)
            }
            "workspaces" => {
                let Some(crate::render::LiveVisual::Workspaces(sample)) = app
                    .samples
                    .get(name)
                    .and_then(|sample| sample.visual.as_ref())
                else {
                    panic!("missing workspaces sample");
                };
                (sample.value, app.models.workspaces.slider.target)
            }
            _ => panic!("unexpected slider {name}"),
        }
    }

    fn send_release(app: &mut DockApp, x: f64, y: f64, now_ms: u64, name: &str) -> f64 {
        send_pointer(
            app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            now_ms,
        );
        if name == "battery" {
            app.models.battery.slider.target
        } else {
            app.models.workspaces.slider.target
        }
    }

    #[test]
    fn long_high_frequency_drag_keeps_work_bounded_and_release_exact() {
        let (mut app, calls) = open_control_panel("volume", 50.0);
        let mut last = (0.0, 0.0);
        for step in 0..500u64 {
            let phase = step % 120;
            let value = if phase < 60 {
                20.0 + phase as f64
            } else {
                80.0 - (phase - 60) as f64
            };
            let (x, y) = continuous_point(&app, "volume", value);
            send_pointer(&mut app, PointerKind::Motion, x, y, 1401 + step);
            app.tick(1401 + step);
            assert!(app.live_commits.pending_len() <= 1);
            assert!(app.live_commits.awaiting_len() <= 1);
            last = (x, y);
        }
        let during = calls.lock().unwrap().len();
        assert!(during > 0, "drag did not commit live updates");
        assert!(during <= 20, "drag sent {during} writes for 500 motions");
        let target = app.live.applet("volume").unwrap().target;
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            last.0,
            last.1,
            1902,
        );
        let entries = calls.lock().unwrap().clone();
        assert!(entries.len() <= 21, "{entries:?}");
        let final_call = entries.last().expect("final commit");
        assert_eq!(final_call["member"], "setVolume");
        assert_eq!(final_call["args"][0], serde_json::json!(target));
        assert_eq!(app.live_commits.pending_len(), 0);
        assert_eq!(app.live_commits.awaiting_len(), 1);
    }

    #[test]
    fn stale_readings_do_not_overwrite_newer_volume_or_brightness_targets() {
        let (mut app, calls) = open_control_panel("volume", 50.0);
        let (mx, my) = continuous_point(&app, "volume", 80.0);
        send_pointer(&mut app, PointerKind::Motion, mx, my, 1510);
        assert_eq!(app.live.applet("volume").unwrap().target, 80.0);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 50.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            1511.0,
        );
        assert_eq!(app.live.applet("volume").unwrap().target, 80.0);
        app.tick(1510);
        app.tick(1543);
        let entries = calls.lock().unwrap().clone();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0]["args"][0], 80.0);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            mx,
            my,
            1600,
        );
        assert_eq!(calls.lock().unwrap().len(), 1);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 80.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            1601.0,
        );
        assert_eq!(app.live_commits.awaiting_len(), 0);

        let (mut app, calls) = open_control_panel("brightness", 50.0);
        let (mx, my) = continuous_point(&app, "brightness", 75.0);
        send_pointer(&mut app, PointerKind::Motion, mx, my, 1510);
        app.apply_brightness_screen(50.0, 1511.0);
        assert_eq!(app.live.applet("brightness").unwrap().target, 75.0);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            mx,
            my,
            1600,
        );
        let entries = calls.lock().unwrap().clone();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0]["domain"], "brightness");
        assert_eq!(entries[0]["member"], "setScreenBrightness");
        assert_eq!(entries[0]["args"][0], 75.0);
        assert_eq!(app.live_commits.pending_len(), 0);
    }

    #[test]
    fn touch_cancel_restores_volume_display_without_committing() {
        let mut app = volume_app("volume-cancel");
        set_volume(&mut app, 50.0, true, SpeakerKind::Speaker, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, "volume", 1000);
        app.tick(1300);
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = control_backend(&calls);
        let (sx, sy) = continuous_point(&app, "volume", 50.0);
        send_touch(&mut app, TouchPhase::Down, sx, sy, 1400);
        assert!(app.models.pointer_drag.is_some());
        let (mx, my) = continuous_point(&app, "volume", 80.0);
        send_touch(&mut app, TouchPhase::Motion, mx, my, 1410);
        assert_eq!(app.live.applet("volume").unwrap().target, 80.0);
        assert!(!app.live.applet("volume").unwrap().muted);
        assert_eq!(app.live_commits.pending_len(), 1);
        assert!(calls.lock().unwrap().is_empty());
        send_touch(&mut app, TouchPhase::Cancel, mx, my, 1420);
        assert!(app.models.pointer_drag.is_none());
        let applet = app.live.applet("volume").unwrap();
        assert_eq!(applet.display, 50.0);
        assert_eq!(applet.target, 50.0);
        assert_eq!(applet.reading, 50.0);
        assert!(applet.muted);
        assert_eq!(app.live_commits.pending_len(), 0);
        assert_eq!(app.live_commits.awaiting_len(), 0);
        app.tick(1600);
        app.tick(2000);
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn hovering_from_one_applet_to_another_animates_the_previous_panel_closed() {
        let mut app = volume_app("hover-switch");
        set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
        app.apply_brightness_screen(80.0, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, "volume", 1000);
        app.tick(1150);
        app.tick(1300);
        assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
        assert_eq!(app.live.panel.growth, 1.0);

        pointer_enter(&mut app, "brightness", 2000);
        assert_eq!(app.panel_hub.current(), Some("brightness"));
        assert_eq!(app.live.panel.name.as_deref(), Some("brightness"));
        assert_eq!(app.live.panel.growth, 0.0);
        assert!(app.live.closing_panels.contains_key("volume"));
        assert_eq!(app.live.closing_panels["volume"].growth, 1.0);
        assert!(app.row.entry("volume").unwrap().panel_open);
        assert!(app.row.entry("brightness").unwrap().panel_open);
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 140.0);
        let volume = app.samples.get("volume").unwrap().live.clone().unwrap();
        assert_eq!(volume.growth, 1.0);
        assert!(
            app.next_deadline_ms()
                .is_some_and(|deadline| deadline <= 2017)
        );

        app.tick(2150);
        let volume = app.samples.get("volume").unwrap().live.clone().unwrap();
        let brightness = app.samples.get("brightness").unwrap().live.clone().unwrap();
        assert!((volume.growth - 0.875).abs() < 0.001, "{}", volume.growth);
        assert!(
            (brightness.growth - 0.5).abs() < 0.001,
            "{}",
            brightness.growth
        );
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 127.0);
        assert_eq!(app.row.entry("brightness").unwrap().panel_oh, 87.0);
        assert!(app.row.entry("volume").unwrap().panel_open);

        app.tick(2299);
        assert!(app.live.closing_panels.contains_key("volume"));
        app.tick(2300);
        assert!(!app.live.closing_panels.contains_key("volume"));
        assert!(!app.row.entry("volume").unwrap().panel_open);
        assert_eq!(app.row.entry("volume").unwrap().panel_oh, 34.0);
        assert_eq!(app.live.panel.name.as_deref(), Some("brightness"));
        assert_eq!(app.live.panel.growth, 1.0);
        assert_eq!(app.panel_hub.current(), Some("brightness"));
    }

    #[test]
    fn reentering_a_retiring_panel_reopens_it_and_retires_the_other() {
        let mut app = volume_app("hover-reentry");
        set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
        app.apply_brightness_screen(80.0, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, "volume", 1000);
        app.tick(1300);
        pointer_enter(&mut app, "brightness", 2000);
        app.tick(2150);
        assert!(app.live.closing_panels.contains_key("volume"));
        pointer_enter(&mut app, "volume", 2150);
        assert_eq!(app.panel_hub.current(), Some("volume"));
        assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
        assert!(!app.live.panel.closing);
        assert!((app.live.panel.growth - 0.875).abs() < 0.001);
        assert!(app.live.closing_panels.contains_key("brightness"));
        assert!(app.row.entry("brightness").unwrap().panel_open);
        app.tick(2200);
        assert_eq!(app.live.panel.growth, 1.0);
        app.tick(2450);
        assert!(!app.live.closing_panels.contains_key("brightness"));
        assert!(!app.row.entry("brightness").unwrap().panel_open);
        assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
    }

    #[test]
    fn opening_animation_steps_intermediate_frames_for_the_full_span() {
        let mut app = volume_app("open-frames");
        set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, "volume", 1000);
        let mut now = 1000u64;
        let mut frames = 0usize;
        let mut intermediate = 0usize;
        while now < 1400 {
            let deadline = app.next_deadline_ms().expect("frame deadline");
            assert!(
                deadline <= now + 18,
                "frame gap at {now}: deadline {deadline}"
            );
            now = deadline;
            app.tick(now);
            frames += 1;
            let growth = app.live.panel.growth;
            if growth > 0.0 && growth < 1.0 {
                intermediate += 1;
            }
            if growth >= 1.0 {
                break;
            }
        }
        assert_eq!(app.live.panel.growth, 1.0);
        assert!(
            intermediate >= 10,
            "only {intermediate} intermediate frames"
        );
        assert!((1299..=1301).contains(&now), "completed at {now}");
        assert!(frames >= 16, "only {frames} frames");
    }

    #[test]
    fn panel_open_close_reopen_and_action_close_match_v1_frame_timelines() {
        let mut app = volume_app("panel-timeline");
        set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
        app.tick(1000);
        pointer_enter(&mut app, "volume", 1000);
        let mut now = 1000u64;
        let mut open_frames = 0usize;
        while app.live.panel.is_animating() {
            now = app.next_deadline_ms().expect("open frame deadline");
            assert!(now <= 1300);
            app.tick(now);
            open_frames += 1;
            let expected = ((now - 1000) as f64 / 300.0).clamp(0.0, 1.0);
            assert!(
                (app.live.panel.growth - expected).abs() < 1e-9,
                "open frame t={now}: growth {} expected {expected}",
                app.live.panel.growth
            );
            if open_frames == 1 {
                assert!(
                    app.live.panel.growth > 0.05 && app.live.panel.growth < 0.06,
                    "v1 opening grows linearly from the start: {}",
                    app.live.panel.growth
                );
            }
        }
        assert_eq!(now, 1300);
        assert!(open_frames >= 17, "open frames {open_frames}");

        pointer_leave(&mut app, 2000);
        assert_eq!(app.live.panel.leave_deadline_ms, Some(2220.0));
        app.tick(2219);
        assert!(!app.live.panel.closing);
        app.tick(2220);
        assert!(app.live.panel.closing);
        let mut close_frames = 0usize;
        let mut now = 2220u64;
        while app.panel_hub.is_open() {
            now = app.next_deadline_ms().expect("close frame deadline");
            assert!(now <= 2520, "close overran at {now}");
            app.tick(now);
            close_frames += 1;
            let t = ((now - 2220) as f64 / 300.0).clamp(0.0, 1.0);
            let expected = 1.0 - t * t * t;
            if app.panel_hub.is_open() {
                assert!(
                    (app.live.panel.growth - expected).abs() < 1e-9,
                    "close frame t={now}: growth {} expected {expected}",
                    app.live.panel.growth
                );
            }
            if close_frames == 1 {
                assert!(
                    app.live.panel.growth > 0.999,
                    "v1 close starts slowly (cubic ease-in), not as reversed linear open: {}",
                    app.live.panel.growth
                );
            }
        }
        assert_eq!(now, 2520);
        assert!(close_frames >= 17, "close frames {close_frames}");

        pointer_enter(&mut app, "volume", 3000);
        app.tick(3300);
        pointer_leave(&mut app, 4000);
        app.tick(4220);
        app.tick(4370);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        pointer_enter(&mut app, "volume", 4370);
        assert!(!app.live.panel.closing);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        let reopen_start = 4370.0_f64;
        let reopen_dur = 300.0 * (1.0 - 0.875);
        app.tick(4387);
        let expected = 0.875 + ((4387.0 - reopen_start) / reopen_dur) * 0.125;
        assert!(
            (app.live.panel.growth - expected).abs() < 1e-6,
            "reopen growth {} expected {expected}",
            app.live.panel.growth
        );
        app.tick(4408);
        assert_eq!(app.live.panel.growth, 1.0);

        for (key, step) in [
            ("wifi", 1usize),
            ("bluetooth", 1),
            ("screengrab", 2),
            ("performance", 1),
            ("media", 0),
        ] {
            let mut action_app = volume_app(&format!("action-stay-{key}"));
            action_app.sync_model_visibility();
            action_app.tick(1000);
            pointer_enter(&mut action_app, key, 1000);
            action_app.tick(1300);
            assert_eq!(action_app.panel_hub.current(), Some(key));
            action_app.run_step_action(key, step, 1300);
            assert!(!action_app.live.panel.closing, "{key} step {step}");
            assert!(
                action_app.panel_hub.is_open(),
                "{key} step {step} closes after selection"
            );
            action_app.tick(1450);
            assert!(
                action_app.panel_hub.is_open(),
                "{key} step {step} did not stay open"
            );
            assert_eq!(action_app.live.panel.growth, 1.0);
        }

        let mut lock_app = volume_app("action-close-lockSession");
        lock_app.sync_model_visibility();
        lock_app.tick(1000);
        pointer_enter(&mut lock_app, "lockSession", 1000);
        lock_app.tick(1300);
        assert_eq!(lock_app.panel_hub.current(), Some("lockSession"));
        lock_app.run_step_action("lockSession", 2, 1300);
        assert!(lock_app.live.panel.closing);
        lock_app.tick(1450);
        assert!((lock_app.live.panel.growth - 0.875).abs() < 1e-9);
        lock_app.tick(1600);
        assert!(!lock_app.panel_hub.is_open());

        let mut key_app = volume_app("escape-close");
        set_volume(&mut key_app, 100.0, false, SpeakerKind::Speaker, 0.0);
        key_app.tick(1000);
        pointer_enter(&mut key_app, "volume", 1000);
        key_app.tick(1300);
        key_app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            1400,
        );
        assert!(key_app.live.panel.closing);
        key_app.tick(1550);
        assert!((key_app.live.panel.growth - 0.875).abs() < 1e-9);
        key_app.tick(1700);
        assert!(!key_app.panel_hub.is_open());
    }

    #[test]
    fn wifi_and_bluetooth_panels_pin_with_their_menu_and_close_animated() {
        for (key, menu_kind) in [
            ("wifi", crate::app::MenuKind::Wifi),
            ("bluetooth", crate::app::MenuKind::Bluetooth),
        ] {
            let mut app = volume_app(&format!("pin-{key}"));
            app.sync_model_visibility();
            app.tick(1000);
            pointer_enter(&mut app, key, 1000);
            app.tick(1300);
            assert_eq!(app.panel_hub.current(), Some(key));
            app.run_step_action(key, 3, 1300);
            assert_eq!(app.menus.open, Some(menu_kind));
            assert!(!app.live.panel.closing);
            assert!(app.panel_hub.is_open());
            for step in [0usize, 1, 2] {
                app.run_step_action(key, step, 1350);
                assert_eq!(
                    app.menus.open,
                    Some(menu_kind),
                    "{key} step {step} closes the pinned menu"
                );
                assert!(
                    app.panel_hub.is_open() && !app.live.panel.closing,
                    "{key} step {step} closes the pinned panel"
                );
            }
            let (x, y) = point_for(&app, key);
            send_pointer(&mut app, PointerKind::Motion, x, y, 1500);
            pointer_leave(&mut app, 1600);
            app.tick(1900);
            assert!(app.panel_hub.is_open());
            assert!(!app.live.panel.closing);
            app.run_step_action(key, 3, 2000);
            assert_eq!(app.menus.open, None);
            assert!(app.live.panel.closing);
            app.tick(2150);
            assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
            app.tick(2300);
            assert!(!app.panel_hub.is_open());

            pointer_enter(&mut app, key, 2400);
            app.tick(2700);
            app.run_step_action(key, 3, 2700);
            assert_eq!(app.menus.open, Some(menu_kind));
            app.close_menu(2800);
            assert!(app.live.panel.closing);
            app.tick(2950);
            assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
            app.tick(3100);
            assert!(!app.panel_hub.is_open());
        }
    }

    #[test]
    fn screengrab_panel_pins_with_its_menu_and_closes_animated() {
        let mut app = volume_app("pin-screengrab");
        app.models.screengrab.hidden = false;
        app.sync_model_visibility();
        app.tick(1000);
        pointer_enter(&mut app, "screengrab", 1000);
        app.tick(1300);
        assert_eq!(app.panel_hub.current(), Some("screengrab"));
        app.run_step_action("screengrab", 0, 1300);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(!app.menus.capture_video);
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        app.run_step_action("screengrab", 2, 1350);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        app.run_step_action("screengrab", 1, 1400);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(app.menus.capture_video);
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        let (x, y) = point_for(&app, "screengrab");
        send_pointer(&mut app, PointerKind::Motion, x, y, 1450);
        pointer_leave(&mut app, 1500);
        app.tick(1800);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(app.panel_hub.is_open());
        assert!(!app.live.panel.closing);
        app.run_step_action("screengrab", 1, 1900);
        assert_eq!(app.menus.open, None);
        assert!(app.live.panel.closing);
        app.tick(2050);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        app.tick(2200);
        assert!(!app.panel_hub.is_open());

        pointer_enter(&mut app, "screengrab", 2300);
        app.tick(2600);
        app.run_step_action("screengrab", 3, 2600);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        pointer_leave(&mut app, 2700);
        app.tick(3000);
        assert!(app.panel_hub.is_open());
        app.close_menu(3100);
        assert!(app.live.panel.closing);
        app.tick(3250);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        app.tick(3400);
        assert!(!app.panel_hub.is_open());
    }

    #[test]
    fn menu_option_click_keeps_panel_pinned_through_visit_when_pointer_leaves() {
        for (key, menu_kind, step) in [
            ("wifi", MenuKind::Wifi, 3usize),
            ("bluetooth", MenuKind::Bluetooth, 3),
            ("screengrab", MenuKind::ScreengrabCapture, 0),
        ] {
            let mut app = volume_app(&format!("menu-option-pin-{key}"));
            app.typed_config.timing.leave_grace = 50.0;
            if key == "screengrab" {
                app.models.screengrab.hidden = false;
            }
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, key, 1_000);
            app.tick(1_300);
            assert_eq!(app.panel_hub.current(), Some(key));

            let (x, y) = step_point(&app, key, step as f64);
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                x,
                y,
                1_400,
            );
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                x,
                y,
                1_410,
            );
            pointer_leave(&mut app, 1_415);
            // Leave grace expires before the snap commit opens the menu.
            app.tick(1_466);
            assert!(
                app.panel_hub.is_open() && !app.live.panel.closing,
                "{key}: pointer leave mid-visit closed the panel"
            );
            let (vx, vy) = point_for(&app, "volume");
            send_pointer(&mut app, PointerKind::Motion, vx, vy, 1_480);
            assert_eq!(app.panel_hub.current(), Some(key));

            let snap = app.typed_config.timing.step_snap;
            let ext = app.typed_config.timing.external_change;
            let commit = 1_410 + snap.ceil() as u64;
            app.tick(commit);
            assert_eq!(app.menus.open, Some(menu_kind), "{key}: menu opens");
            assert!(
                app.panel_hub.is_open() && !app.live.panel.closing,
                "{key}: panel stays pinned after commit"
            );
            let settled_at = commit + ext.ceil() as u64 + 20;
            app.tick(settled_at);
            assert_eq!(app.menus.open, Some(menu_kind));
            assert!(app.panel_hub.is_open() && !app.live.panel.closing);
            assert_eq!(app.menus.option_pin, None);
            let settled = app.models.step_live(key).unwrap();
            assert_eq!((settled.display, settled.target), (0.0, 0.0));
            assert!(!settled.is_animating());

            let (vx, vy) = point_for(&app, "volume");
            send_pointer(&mut app, PointerKind::Motion, vx, vy, settled_at + 10);
            assert_eq!(app.panel_hub.current(), Some(key));
            assert_eq!(app.menus.open, Some(menu_kind));

            let close_at = settled_at + 100;
            app.close_menu(close_at);
            assert_eq!(app.menus.open, None);
            assert!(app.live.panel.closing);
            app.tick(close_at + (app.typed_config.timing.pill_anim / 2.0).ceil() as u64);
            assert!(app.live.panel.growth > 0.0 && app.live.panel.growth < 1.0);
            app.tick(close_at + app.typed_config.timing.pill_anim.ceil() as u64 + 20);
            assert!(!app.panel_hub.is_open());
        }
    }

    #[test]
    fn screengrab_capture_mode_switch_pins_through_visit_when_pointer_leaves() {
        let mut app = volume_app("capture-mode-pin-leave");
        app.typed_config.timing.leave_grace = 50.0;
        app.models.screengrab.hidden = false;
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, "screengrab", 1_000);
        app.tick(1_300);
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;

        let (x0, y0) = step_point(&app, "screengrab", 0.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            1_400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            1_410,
        );
        let still_commit = 1_410 + snap.ceil() as u64;
        app.tick(still_commit);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(!app.menus.capture_video);
        app.tick(still_commit + ext.ceil() as u64 + 20);

        let (x1, y1) = step_point(&app, "screengrab", 1.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x1,
            y1,
            2_000,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x1,
            y1,
            2_010,
        );
        pointer_leave(&mut app, 2_015);
        app.tick(2_066);
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        let video_commit = 2_010 + snap.ceil() as u64;
        app.tick(video_commit);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(app.menus.capture_video);
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        app.tick(video_commit + ext.ceil() as u64 + 20);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        let settled = app.models.step_live("screengrab").unwrap();
        assert_eq!((settled.display, settled.target), (0.0, 0.0));

        let reselect_at = video_commit + ext.ceil() as u64 + 100;
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x1,
            y1,
            reselect_at,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x1,
            y1,
            reselect_at + 10,
        );
        let close_commit = reselect_at + 10 + snap.ceil() as u64;
        app.tick(close_commit);
        assert_eq!(app.menus.open, None);
        assert!(app.live.panel.closing);
        app.tick(close_commit + (app.typed_config.timing.pill_anim / 2.0).ceil() as u64);
        assert!(app.live.panel.growth > 0.0 && app.live.panel.growth < 1.0);
        app.tick(close_commit + app.typed_config.timing.pill_anim.ceil() as u64 + 20);
        assert!(!app.panel_hub.is_open());
    }

    #[test]
    fn normal_leave_grace_still_closes_unpinned_menu_applet_panels() {
        for key in ["wifi", "bluetooth", "screengrab"] {
            let mut app = volume_app(&format!("leave-grace-{key}"));
            if key == "screengrab" {
                app.models.screengrab.hidden = false;
            }
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, key, 1_000);
            app.tick(1_300);
            assert_eq!(app.panel_hub.current(), Some(key));
            assert_eq!(app.menus.open, None);
            pointer_leave(&mut app, 1_400);
            app.tick(1_400 + app.typed_config.timing.leave_grace.ceil() as u64);
            assert!(app.live.panel.closing, "{key}: leave grace starts close");
            app.tick(
                1_400
                    + app.typed_config.timing.leave_grace.ceil() as u64
                    + app.typed_config.timing.pill_anim.ceil() as u64
                    + 20,
            );
            assert!(!app.panel_hub.is_open(), "{key}: panel closes");
        }
    }

    #[test]
    fn screengrab_disc_stays_default_on_action_clicks_and_tracks_recording_and_menu() {
        use std::sync::{Arc, Mutex};
        struct RecordingDomain(Arc<Mutex<bool>>);
        impl tinshell_applets::domains::Domain for RecordingDomain {
            fn name(&self) -> &'static str {
                "screengrab"
            }
            fn members(&self) -> &'static [&'static str] {
                &["isRecording", "startRecording", "stopRecording"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "isRecording" => Ok(serde_json::json!(*self.0.lock().unwrap())),
                    "startRecording" => {
                        *self.0.lock().unwrap() = true;
                        Ok(serde_json::Value::Null)
                    }
                    "stopRecording" => {
                        *self.0.lock().unwrap() = false;
                        Ok(serde_json::Value::Null)
                    }
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        let recording = Arc::new(Mutex::new(false));
        let mut app = volume_app("screengrab-disc");
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(RecordingDomain(recording.clone())));
        app.backend = backend;
        app.models.screengrab.hidden = false;
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, "screengrab", 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some("screengrab"));
        let step_state = |app: &DockApp| {
            let step = app.models.step_live("screengrab").unwrap();
            (step.display, step.target)
        };
        assert_eq!(step_state(&app), (0.0, 0.0));

        let (x2, y2) = step_point(&app, "screengrab", 2.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x2,
            y2,
            1_400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x2,
            y2,
            1_410,
        );
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let after_release = app.models.step_live("screengrab").unwrap().display;
        assert_eq!(after_release, 0.0);
        app.tick(1_410 + (snap / 2.0).ceil() as u64);
        let mid_snap = app.models.step_live("screengrab").unwrap().display;
        assert!(
            mid_snap > 0.0 && mid_snap < 2.0,
            "action click visits option 2 mid-snap: {mid_snap}"
        );
        let commit_ms = 1_410 + snap.ceil() as u64;
        app.tick(commit_ms);
        let committed = app.models.step_live("screengrab").unwrap();
        assert_eq!((committed.display, committed.target), (2.0, 0.0));
        assert!(committed.is_animating());
        app.tick(commit_ms + (ext / 2.0).ceil() as u64);
        let mid_return = app.models.step_live("screengrab").unwrap().display;
        assert!(mid_return > 0.0 && mid_return < 2.0);
        app.tick(commit_ms + ext.ceil() as u64);
        assert_eq!(
            step_state(&app),
            (0.0, 0.0),
            "action click settles back on the default slot after visiting"
        );

        *recording.lock().unwrap() = true;
        app.models.screengrab.recording = true;
        app.tick(2_000);
        let settled = 2_000 + app.typed_config.timing.external_change.ceil() as u64 + 20;
        app.tick(settled);
        assert_eq!(
            step_state(&app),
            (1.0, 1.0),
            "recording active moves the disc to the recording glyph"
        );
        let next = assert_step_click_visit(&mut app, "screengrab", 2.0, 1.0, settled + 100);
        assert_eq!(
            step_state(&app),
            (1.0, 1.0),
            "action click during recording visits and returns to the recording glyph"
        );

        *recording.lock().unwrap() = false;
        app.models.screengrab.recording = false;
        app.tick(next + 100);
        app.tick(next + 100 + ext.ceil() as u64 + 20);
        assert_eq!(
            step_state(&app),
            (0.0, 0.0),
            "stopping recording returns the disc to the default slot"
        );

        let menu_open_at = next + 100 + ext.ceil() as u64 + 100;
        let (x3, y3) = step_point(&app, "screengrab", 3.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x3,
            y3,
            menu_open_at,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x3,
            y3,
            menu_open_at + 10,
        );
        let menu_open_commit = menu_open_at + 10 + snap.ceil() as u64 + 10;
        app.tick(menu_open_commit);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert_eq!(
            step_state(&app),
            (3.0, 3.0),
            "open settings menu holds the disc on the menu slot"
        );

        let visit_done =
            assert_step_click_visit(&mut app, "screengrab", 2.0, 3.0, menu_open_commit + 100);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert!(
            app.panel_hub.is_open() && !app.live.panel.closing,
            "settings menu stays pinned while the disc visits another option"
        );
        assert_eq!(step_state(&app), (3.0, 3.0));

        let close_at = visit_done + 100;
        app.close_menu(close_at);
        assert_eq!(app.menus.open, None);
        app.tick(close_at + (ext / 2.0).ceil() as u64);
        let closing_display = app.models.step_live("screengrab").unwrap().display;
        assert!(
            closing_display > 0.0 && closing_display < 3.0,
            "closing the menu glides the disc from the settings slot"
        );
        app.tick(close_at + ext.ceil() as u64 + 20);
        assert_eq!(
            step_state(&app),
            (0.0, 0.0),
            "closing the menu never latches the menu or action slot"
        );
    }

    #[test]
    fn screengrab_disc_visit_matches_wifi_and_bluetooth_across_orientations_and_menus() {
        for position in ["bottom-middle", "right-middle"] {
            for key in ["wifi", "bluetooth", "screengrab"] {
                let mut app = volume_app(&format!("visit-{position}-{key}"));
                app.set_screen_size(1440.0, 900.0);
                app.apply_overflow_mode(OverflowMode::Show);
                app.commit_position(position);
                if key == "screengrab" {
                    app.models.screengrab.hidden = false;
                }
                app.sync_model_visibility();
                app.tick(1_000);
                pointer_enter(&mut app, key, 1_000);
                app.tick(1_300);
                assert_eq!(app.panel_hub.current(), Some(key));
                let done = assert_step_click_visit(&mut app, key, 2.0, 0.0, 1_400);
                assert_step_drag_visit(&mut app, key, 0.0, 2.0, 0.0, done + 100);
            }
            for (key, menu_kind) in [
                ("wifi", MenuKind::Wifi),
                ("bluetooth", MenuKind::Bluetooth),
                ("screengrab", MenuKind::ScreengrabSettings),
            ] {
                let mut app = volume_app(&format!("menu-visit-{position}-{key}"));
                app.set_screen_size(1440.0, 900.0);
                app.apply_overflow_mode(OverflowMode::Show);
                app.commit_position(position);
                if key == "screengrab" {
                    app.models.screengrab.hidden = false;
                }
                app.sync_model_visibility();
                app.tick(1_000);
                pointer_enter(&mut app, key, 1_000);
                app.tick(1_300);
                let (x3, y3) = step_point(&app, key, 3.0);
                send_pointer(
                    &mut app,
                    PointerKind::Press(PRIMARY_POINTER_BUTTON),
                    x3,
                    y3,
                    1_400,
                );
                send_pointer(
                    &mut app,
                    PointerKind::Release(PRIMARY_POINTER_BUTTON),
                    x3,
                    y3,
                    1_410,
                );
                let snap = app.typed_config.timing.step_snap;
                let ext = app.typed_config.timing.external_change;
                let commit = 1_410 + snap.ceil() as u64;
                app.tick(commit);
                assert_eq!(app.menus.open, Some(menu_kind), "{position} {key} menu");
                assert!(
                    app.panel_hub.is_open() && !app.live.panel.closing,
                    "{position} {key} panel stays pinned"
                );
                let step = app.models.step_live(key).unwrap();
                assert_eq!(step.display, 3.0);
                if key == "screengrab" {
                    assert_eq!(step.target, 3.0);
                    assert!(!step.is_animating());
                } else {
                    assert_eq!(step.target, 0.0);
                    assert!(step.is_animating());
                    app.tick(commit + ext.ceil() as u64);
                    let settled = app.models.step_live(key).unwrap();
                    assert_eq!((settled.display, settled.target), (0.0, 0.0));
                }
                let close_at = commit + ext.ceil() as u64 + 100;
                app.close_menu(close_at);
                assert_eq!(app.menus.open, None);
                assert!(app.live.panel.closing);
                app.tick(close_at + ext.ceil() as u64 + 20);
                app.tick(close_at + app.typed_config.timing.pill_anim.ceil() as u64 + 20);
                assert!(!app.panel_hub.is_open());
                let settled = app.models.step_live(key).unwrap();
                assert_eq!((settled.display, settled.target), (0.0, 0.0));
            }
        }
    }

    #[test]
    fn screengrab_visits_in_recording_settings_and_capture_modes_across_orientations() {
        use std::sync::{Arc, Mutex};
        struct RecordingDomain(Arc<Mutex<bool>>);
        impl tinshell_applets::domains::Domain for RecordingDomain {
            fn name(&self) -> &'static str {
                "screengrab"
            }
            fn members(&self) -> &'static [&'static str] {
                &["isRecording", "startRecording", "stopRecording"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "isRecording" => Ok(serde_json::json!(*self.0.lock().unwrap())),
                    "startRecording" => {
                        *self.0.lock().unwrap() = true;
                        Ok(serde_json::Value::Null)
                    }
                    "stopRecording" => {
                        *self.0.lock().unwrap() = false;
                        Ok(serde_json::Value::Null)
                    }
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        for position in ["bottom-middle", "right-middle"] {
            let mut app = volume_app(&format!("screengrab-modes-{position}"));
            let recording = Arc::new(Mutex::new(false));
            let mut backend = tinshell_applets::Backend::empty();
            backend.register_domain(Box::new(RecordingDomain(recording.clone())));
            app.backend = backend;
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position(position);
            app.models.screengrab.hidden = false;
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, "screengrab", 1_000);
            app.tick(1_300);
            let snap = app.typed_config.timing.step_snap;
            let ext = app.typed_config.timing.external_change;

            *recording.lock().unwrap() = true;
            app.models.screengrab.recording = true;
            app.tick(1_400);
            app.tick(1_400 + ext.ceil() as u64 + 20);
            let step = app.models.step_live("screengrab").unwrap();
            assert_eq!((step.display, step.target), (1.0, 1.0));
            let done = assert_step_click_visit(&mut app, "screengrab", 2.0, 1.0, 1_800);
            assert_eq!(app.menus.open, None);
            assert_eq!(
                (
                    app.models.step_live("screengrab").unwrap().display,
                    app.models.step_live("screengrab").unwrap().target
                ),
                (1.0, 1.0),
                "recording focus visits and returns to the recording glyph"
            );

            let settings_at = done + 100;
            let (x3, y3) = step_point(&app, "screengrab", 3.0);
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                x3,
                y3,
                settings_at,
            );
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                x3,
                y3,
                settings_at + 10,
            );
            let settings_commit = settings_at + 10 + snap.ceil() as u64;
            app.tick(settings_commit);
            assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
            app.tick(settings_commit + ext.ceil() as u64 + 20);
            let step = app.models.step_live("screengrab").unwrap();
            assert_eq!(
                (step.display, step.target),
                (1.0, 1.0),
                "recording glyph wins while settings menu is open"
            );
            let settings_done = assert_step_click_visit(
                &mut app,
                "screengrab",
                2.0,
                1.0,
                settings_commit + ext.ceil() as u64 + 100,
            );
            assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
            assert!(app.panel_hub.is_open() && !app.live.panel.closing);
            app.close_menu(settings_done + 100);
            app.tick(settings_done + 100 + ext.ceil() as u64 + 20);
            assert_eq!(
                (
                    app.models.step_live("screengrab").unwrap().display,
                    app.models.step_live("screengrab").unwrap().target
                ),
                (1.0, 1.0),
                "closing settings while recording returns to the recording glyph"
            );
            *recording.lock().unwrap() = false;
            app.models.screengrab.recording = false;
            let stop_at = settings_done + 100 + ext.ceil() as u64 + 100;
            app.tick(stop_at);
            app.tick(stop_at + ext.ceil() as u64 + 20);
            let step = app.models.step_live("screengrab").unwrap();
            assert_eq!((step.display, step.target), (0.0, 0.0));

            let mut app = volume_app(&format!("screengrab-capture-modes-{position}"));
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position(position);
            app.models.screengrab.hidden = false;
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, "screengrab", 1_000);
            app.tick(1_300);
            let snap = app.typed_config.timing.step_snap;
            let ext = app.typed_config.timing.external_change;
            let (x0, y0) = step_point(&app, "screengrab", 0.0);
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                x0,
                y0,
                1_400,
            );
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                x0,
                y0,
                1_410,
            );
            let still_commit = 1_410 + snap.ceil() as u64;
            app.tick(still_commit);
            assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
            assert!(!app.menus.capture_video);
            let video_done = assert_step_click_visit(
                &mut app,
                "screengrab",
                1.0,
                0.0,
                still_commit + ext.ceil() as u64 + 100,
            );
            assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
            assert!(app.menus.capture_video);
            assert!(app.panel_hub.is_open() && !app.live.panel.closing);
            let close_at = video_done + 100;
            app.tick(close_at + snap.ceil() as u64);
            app.close_menu(close_at + snap.ceil() as u64);
            assert_eq!(app.menus.open, None);
            assert!(app.live.panel.closing);
            app.tick(
                close_at
                    + snap.ceil() as u64
                    + app.typed_config.timing.pill_anim.ceil() as u64
                    + 20,
            );
            assert!(!app.panel_hub.is_open());
            let step = app.models.step_live("screengrab").unwrap();
            assert_eq!((step.display, step.target), (0.0, 0.0));
        }
    }

    #[test]
    fn power_action_click_keeps_disc_at_default_without_skipping_the_action() {
        use std::sync::{Arc, Mutex};
        struct PowerDomain(Arc<Mutex<Vec<serde_json::Value>>>);
        impl tinshell_applets::domains::Domain for PowerDomain {
            fn name(&self) -> &'static str {
                "power"
            }
            fn members(&self) -> &'static [&'static str] {
                &["executePowerAction", "isInhibitActive"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                if member == "executePowerAction" {
                    self.0
                        .lock()
                        .unwrap()
                        .push(serde_json::Value::Array(args.to_vec()));
                }
                Ok(serde_json::Value::Null)
            }
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = volume_app("power-disc");
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(PowerDomain(calls.clone())));
        app.backend = backend;
        let geometry = app.row.geometry().clone();
        let (x, y) = step_point(&app, "power", 2.0);
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        app.models.pointer_drag = Some(crate::applet_live::PanelPointer {
            name: "power".into(),
            press_coord: coord,
            anchor_value: 0.0,
            anchor_centre: coord,
            start_display: 0.0,
            start_muted: false,
            dragging: false,
            from_touch: false,
            origin: PanelOrigin::Pointer,
        });
        app.finish_panel_drag(x, y, 1_000.0);
        assert!(
            calls.lock().unwrap().is_empty(),
            "power action fired before the generic snap commit"
        );
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        app.tick(1_000 + snap.ceil() as u64);
        assert!(calls.lock().unwrap().iter().any(|call| {
            call.as_array().is_some_and(|args| {
                args.first().and_then(serde_json::Value::as_str) == Some("reboot")
            })
        }));
        let step = app.models.step_live("power").expect("power step");
        assert_eq!(step.target, 0.0);
        assert!((step.display - 2.0).abs() < 0.001);
        assert!(step.is_animating());
        app.tick(1_000 + snap.ceil() as u64 + ext.ceil() as u64 + 20);
        let step = app.models.step_live("power").expect("power step");
        assert_eq!((step.display, step.target), (0.0, 0.0));
        assert!(!step.is_animating());
    }

    #[test]
    fn power_disc_drag_selects_option_and_commits_on_release() {
        use std::sync::{Arc, Mutex};
        struct PowerDomain(Arc<Mutex<Vec<serde_json::Value>>>);
        impl tinshell_applets::domains::Domain for PowerDomain {
            fn name(&self) -> &'static str {
                "power"
            }
            fn members(&self) -> &'static [&'static str] {
                &["executePowerAction", "isInhibitActive"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                if member == "executePowerAction" {
                    self.0
                        .lock()
                        .unwrap()
                        .push(serde_json::Value::Array(args.to_vec()));
                }
                Ok(serde_json::Value::Null)
            }
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = volume_app("power-drag");
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(PowerDomain(calls.clone())));
        app.backend = backend;
        app.set_screen_size(1440.0, 900.0);
        app.commit_position("bottom-middle");
        app.apply_overflow_mode(OverflowMode::Show);
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, "power", 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some("power"));
        let (x0, y0) = step_point(&app, "power", 0.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            1_400,
        );
        let mut now = 1_410;
        let mut last = (x0, y0);
        let mut previous = 0.0f64;
        for target in [0.8, 1.6, 2.4, 3.0] {
            let (mx, my) = step_point(&app, "power", target);
            send_pointer(&mut app, PointerKind::Motion, mx, my, now);
            let dragged = app.models.step_live("power").expect("power step").display;
            assert!(
                dragged > previous + 0.5,
                "power drag did not advance toward {target}: {dragged}"
            );
            assert!(
                (dragged - target).abs() < 0.3,
                "power drag stopped following pointer at {target}: {dragged}"
            );
            previous = dragged;
            app.tick(now + 32);
            app.tick(now + 64);
            let held = app.models.step_live("power").expect("power step").display;
            assert!(
                (held - dragged).abs() < 0.001,
                "power disc returned mid-drag: {dragged} -> {held}"
            );
            assert!(calls.lock().unwrap().is_empty(), "power fired during drag");
            last = (mx, my);
            now += 100;
        }
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            last.0,
            last.1,
            now,
        );
        assert!(
            calls.lock().unwrap().is_empty(),
            "power action fired before release snap commit"
        );
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let commit = now + snap.ceil() as u64;
        app.tick(commit);
        assert!(
            calls.lock().unwrap().iter().any(|call| {
                call.as_array().is_some_and(|args| {
                    args.first().and_then(serde_json::Value::as_str) == Some("shutdown")
                })
            }),
            "power drag release did not commit selected action"
        );
        let step = app.models.step_live("power").expect("power step");
        assert_eq!(step.target, 0.0, "power drag did not target resting slot");
        assert!((step.display - 3.0).abs() < 0.001);
        assert!(step.is_animating());
        app.tick(commit + (ext / 2.0).ceil() as u64);
        let mid = app.models.step_live("power").unwrap().display;
        assert!(mid > 0.0 && mid < 3.0, "power return glide jumped: {mid}");
        app.tick(commit + ext.ceil() as u64 + 20);
        let settled = app.models.step_live("power").unwrap();
        assert_eq!((settled.display, settled.target), (0.0, 0.0));
        assert!(!settled.is_animating());
    }

    #[test]
    fn menu_open_hover_reaches_other_applets_while_pinned_panel_stays() {
        for (pinned, menu_kind, step) in [
            ("wifi", MenuKind::Wifi, 3usize),
            ("bluetooth", MenuKind::Bluetooth, 3),
            ("screengrab", MenuKind::ScreengrabSettings, 3),
        ] {
            let mut app = volume_app(&format!("menu-hover-reach-{pinned}"));
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, pinned, 1_000);
            app.tick(1_300);
            assert_eq!(app.panel_hub.current(), Some(pinned));
            app.run_step_action(pinned, step, 1_300);
            assert_eq!(app.menus.open, Some(menu_kind));
            assert_eq!(app.panel_hub.current(), Some(pinned));
            let (x, y) = point_for(&app, "volume");
            send_pointer(&mut app, PointerKind::Motion, x, y, 1_400);
            assert_eq!(
                app.router.hover_target.as_deref(),
                Some("volume"),
                "{menu_kind:?}: pointer route reaches the hovered applet"
            );
            assert!(
                app.row.cursor_inside().contains("volume"),
                "{menu_kind:?}: hover state reaches the hovered applet"
            );
            app.tick(1_500);
            assert_eq!(app.menus.open, Some(menu_kind));
            assert_eq!(
                app.panel_hub.current(),
                Some(pinned),
                "{menu_kind:?}: pinned panel stays"
            );
            app.close_menu(1_600);
            let mut now = 1_600u64;
            let mut guard = 0;
            while app.panel_hub.is_open() {
                now = app.next_deadline_ms().expect("panel close deadline");
                app.tick(now);
                guard += 1;
                assert!(guard < 60, "{menu_kind:?}: panel close did not settle");
            }
            send_pointer(&mut app, PointerKind::Motion, x, y, now + 10);
            app.tick(now + 20);
            assert_eq!(
                app.panel_hub.current(),
                Some("volume"),
                "{menu_kind:?}: hover resumes without a leave after the menu closes"
            );
        }
    }

    #[test]
    fn lock_session_action_click_keeps_disc_at_default_and_toggles_notifications() {
        use std::sync::{Arc, Mutex};
        struct NotificationsDomain(Arc<Mutex<Vec<bool>>>);
        impl tinshell_applets::domains::Domain for NotificationsDomain {
            fn name(&self) -> &'static str {
                "notifications"
            }
            fn members(&self) -> &'static [&'static str] {
                &["isDndEnabled", "setDnd"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                if member == "setDnd" {
                    let desired = args[0].as_bool().expect("bool setDnd argument");
                    self.0.lock().unwrap().push(desired);
                    return Ok(serde_json::Value::Bool(desired));
                }
                Ok(serde_json::Value::Bool(false))
            }
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = volume_app("lock-session-disc");
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(NotificationsDomain(calls.clone())));
        app.backend = backend;
        let geometry = app.row.geometry().clone();
        let (x, y) = step_point(&app, "lockSession", 1.0);
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        app.models.pointer_drag = Some(crate::applet_live::PanelPointer {
            name: "lockSession".into(),
            press_coord: coord,
            anchor_value: 0.0,
            anchor_centre: coord,
            start_display: 0.0,
            start_muted: false,
            dragging: false,
            from_touch: false,
            origin: PanelOrigin::Pointer,
        });
        app.finish_panel_drag(x, y, 1_000.0);
        assert!(
            calls.lock().unwrap().is_empty(),
            "lockSession action fired before the generic snap commit"
        );
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        app.tick(1_000 + snap.ceil() as u64);
        assert_eq!(calls.lock().unwrap().as_slice(), &[true]);
        assert!(app.models.lock_session.dnd_enabled);
        let step = app
            .models
            .step_live("lockSession")
            .expect("lockSession step");
        assert_eq!(step.target, 0.0);
        assert!((step.display - 1.0).abs() < 0.001);
        assert!(step.is_animating());
        app.tick(1_000 + snap.ceil() as u64 + ext.ceil() as u64 + 20);
        let step = app
            .models
            .step_live("lockSession")
            .expect("lockSession step");
        assert_eq!((step.display, step.target), (0.0, 0.0));
        assert!(!step.is_animating());
    }

    #[test]
    fn lock_session_disc_drag_selects_option_and_commits_on_release() {
        use std::sync::{Arc, Mutex};
        struct NotificationsDomain(Arc<Mutex<Vec<bool>>>);
        impl tinshell_applets::domains::Domain for NotificationsDomain {
            fn name(&self) -> &'static str {
                "notifications"
            }
            fn members(&self) -> &'static [&'static str] {
                &["isDndEnabled", "setDnd"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                if member == "setDnd" {
                    let desired = args[0].as_bool().expect("bool setDnd argument");
                    self.0.lock().unwrap().push(desired);
                    return Ok(serde_json::Value::Bool(desired));
                }
                Ok(serde_json::Value::Bool(false))
            }
        }
        let dnd_calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = volume_app("lock-drag");
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(NotificationsDomain(dnd_calls.clone())));
        app.backend = backend;
        app.set_screen_size(1440.0, 900.0);
        app.commit_position("bottom-middle");
        app.apply_overflow_mode(OverflowMode::Show);
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, "lockSession", 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some("lockSession"));
        let (x0, y0) = step_point(&app, "lockSession", 0.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            1_400,
        );
        let mut now = 1_410;
        let mut last = (x0, y0);
        let mut previous = 0.0f64;
        for target in [0.3, 0.7, 1.0, 1.3] {
            let (mx, my) = step_point(&app, "lockSession", target);
            send_pointer(&mut app, PointerKind::Motion, mx, my, now);
            let dragged = app
                .models
                .step_live("lockSession")
                .expect("lockSession step")
                .display;
            assert!(
                dragged > previous,
                "lockSession drag did not advance toward {target}: {dragged}"
            );
            assert!(
                (dragged - target).abs() < 0.2,
                "lockSession drag stopped following pointer at {target}: {dragged}"
            );
            previous = dragged;
            app.tick(now + 32);
            app.tick(now + 64);
            let held = app
                .models
                .step_live("lockSession")
                .expect("lockSession step")
                .display;
            assert!(
                (held - dragged).abs() < 0.001,
                "lockSession disc returned mid-drag: {dragged} -> {held}"
            );
            assert!(dnd_calls.lock().unwrap().is_empty());
            last = (mx, my);
            now += 100;
        }
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            last.0,
            last.1,
            now,
        );
        assert!(
            dnd_calls.lock().unwrap().is_empty(),
            "lockSession action fired before release snap commit"
        );
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let commit = now + snap.ceil() as u64;
        app.tick(commit);
        assert_eq!(dnd_calls.lock().unwrap().as_slice(), &[true]);
        assert!(app.models.lock_session.dnd_enabled);
        let step = app
            .models
            .step_live("lockSession")
            .expect("lockSession step");
        assert_eq!(step.target, 0.0);
        assert!((step.display - 1.0).abs() < 0.001);
        assert!(step.is_animating());
        app.tick(commit + (ext / 2.0).ceil() as u64);
        let mid = app
            .models
            .step_live("lockSession")
            .expect("lockSession step")
            .display;
        assert!(
            mid > 0.0 && mid < 1.0,
            "lockSession return glide jumped: {mid}"
        );
        app.tick(commit + ext.ceil() as u64 + 20);
        let settled = app
            .models
            .step_live("lockSession")
            .expect("lockSession step");
        assert_eq!((settled.display, settled.target), (0.0, 0.0));
        assert!(!settled.is_animating());
    }

    #[test]
    fn lock_session_option_and_disc_glyphs_map_all_states() {
        let mut app = app("lock-session-glyphs");
        let config = app.typed_config.clone();
        let icons = &config.appearance.icons;
        assert_eq!(icons.notifications, "\u{f0f3}");
        assert_eq!(icons.notifications_blocked, "\u{f1f6}");
        assert_eq!(icons.lock_session_disc_glyph(false, false), "\u{f033f}");
        assert_eq!(icons.lock_session_disc_glyph(false, true), "\u{f16ac}");
        assert_eq!(icons.lock_session_disc_glyph(true, false), "\u{f033e}");
        assert_eq!(icons.lock_session_disc_glyph(true, true), "\u{f16a9}");
        let danger = config.appearance.menu.danger;
        let normal_disc = crate::config::ConfigColour {
            rgb: [0.9, 0.9, 0.9],
            alpha: 1.0,
        };
        assert_eq!(config.lock_session_disc_colour(false, false), normal_disc);
        assert_eq!(config.lock_session_disc_colour(false, true), danger);
        assert_eq!(config.lock_session_disc_colour(true, false), danger);
        assert_eq!(config.lock_session_disc_colour(true, true), danger);
        let step_colours = &config.appearance.step_colours.lock_session;
        assert_eq!(
            config.lock_session_step_colour(0, false, false),
            normal_disc
        );
        assert_eq!(config.lock_session_step_colour(0, false, true), normal_disc);
        assert!(config.lock_session_option_matches_disc(false, false, "\u{f033f}", normal_disc));
        assert!(config.lock_session_option_matches_disc(true, false, "\u{f033e}", danger));
        assert!(!config.lock_session_option_matches_disc(false, true, "\u{f033f}", normal_disc));
        assert!(!config.lock_session_option_matches_disc(true, true, "\u{f033e}", danger));
        assert!(!config.lock_session_option_matches_disc(false, false, "\u{f033f}", danger));
        assert_eq!(config.lock_session_step_colour(0, true, false), danger);
        assert_eq!(config.lock_session_step_colour(0, true, true), danger);
        assert_eq!(
            config.lock_session_step_colour(1, false, false),
            step_colours[1]
        );
        assert_eq!(config.lock_session_step_colour(1, false, true), danger);
        assert_eq!(config.lock_session_step_colour(1, true, true), danger);
        assert_eq!(
            config.lock_session_step_colour(2, true, true),
            step_colours[2]
        );
        assert_eq!(
            config.lock_session_step_colour(3, true, true),
            step_colours[3]
        );
        for (inhibit, dnd_enabled, expected) in [
            (false, false, "\u{f033f}"),
            (false, true, "\u{f16ac}"),
            (true, false, "\u{f033e}"),
            (true, true, "\u{f16a9}"),
        ] {
            app.models.lock_session.inhibit = inhibit;
            app.models.lock_session.dnd_enabled = dnd_enabled;
            let sample = app
                .models
                .step_sample("lockSession", &config, 0.0, 0.0, None);
            assert_eq!(
                sample.icon,
                crate::live::StepIcon::LockSession {
                    inhibit,
                    dnd_enabled,
                }
            );
            assert_eq!(
                app.typed_config
                    .appearance
                    .icons
                    .lock_session_disc_glyph(inhibit, dnd_enabled),
                expected
            );
        }

        app.models.lock_session.inhibit = false;
        app.models.lock_session.dnd_enabled = false;
        let initial = app.models.step_emojis("lockSession", &config);
        assert_eq!(initial[0], "\u{f033f}");
        assert_eq!(initial[1], "\u{f0f3}");
        assert_eq!(initial[2], icons.lock);
        assert_eq!(initial[3], icons.logout);
        app.models.lock_session.inhibit = true;
        let locked = app.models.step_emojis("lockSession", &config);
        assert_eq!(locked[0], "\u{f033e}");
        assert_eq!(locked[1], "\u{f0f3}");
        app.models.lock_session.dnd_enabled = true;
        let locked_blocked = app.models.step_emojis("lockSession", &config);
        assert_eq!(locked_blocked[0], "\u{f033e}");
        assert_eq!(locked_blocked[1], "\u{f1f6}");
        app.models.lock_session.inhibit = false;
        let unlocked_blocked = app.models.step_emojis("lockSession", &config);
        assert_eq!(unlocked_blocked[0], "\u{f033f}");
        assert_eq!(unlocked_blocked[1], "\u{f1f6}");
        app.models.lock_session.dnd_enabled = false;
        let state_path = app.env.paths.state_file("notifications", "state.json");

        app.run_step_action("lockSession", 1, 1_000);
        assert!(app.models.lock_session.dnd_enabled);
        let blocked = app.models.step_emojis("lockSession", &app.typed_config);
        assert_eq!(blocked[1], "\u{f1f6}");
        assert_eq!(blocked[0], initial[0]);
        assert_eq!(blocked[2], initial[2]);
        assert_eq!(blocked[3], initial[3]);
        let sample = app
            .models
            .step_sample("lockSession", &app.typed_config, 1_000.0, 0.0, None);
        assert_eq!(sample.steps[1], "\u{f1f6}");
        assert_eq!(
            sample.icon,
            crate::live::StepIcon::LockSession {
                inhibit: false,
                dnd_enabled: true,
            }
        );
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored["dndEnabled"], serde_json::Value::Bool(true));

        app.run_step_action("lockSession", 1, 2_000);
        assert!(!app.models.lock_session.dnd_enabled);
        let allowed = app.models.step_emojis("lockSession", &app.typed_config);
        assert_eq!(allowed[1], "\u{f0f3}");
        assert_eq!(allowed[0], initial[0]);
        assert_eq!(allowed[2], initial[2]);
        assert_eq!(allowed[3], initial[3]);
        let sample = app
            .models
            .step_sample("lockSession", &app.typed_config, 2_000.0, 0.0, None);
        assert_eq!(sample.steps[1], "\u{f0f3}");
        assert_eq!(
            sample.icon,
            crate::live::StepIcon::LockSession {
                inhibit: false,
                dnd_enabled: false,
            }
        );
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored["dndEnabled"], serde_json::Value::Bool(false));
    }

    #[test]
    fn lock_session_reflects_external_dnd_state_and_pushed_updates() {
        let mut app = app("lock-session-dnd-external");
        app.backend = tinshell_applets::Backend::for_paths(&app.env.paths);
        let state_path = app.env.paths.state_file("notifications", "state.json");

        match app
            .backend
            .call("notifications", "setDnd", &[serde_json::json!(true)])
        {
            tinshell_ipc::applets::AppletEnvelope::Ok(value) => {
                assert_eq!(value, serde_json::json!(true));
            }
            other => panic!("unexpected setDnd reply {other:?}"),
        }
        assert!(!app.models.lock_session.dnd_enabled);
        app.backend_poll_deadlines.clear();
        app.backend_poll_deadlines
            .insert("lockSession".to_string(), 5_000);
        app.poll_backend(1_000);
        assert!(app.models.lock_session.dnd_enabled);
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[1],
            "\u{f1f6}"
        );

        std::fs::write(
            &state_path,
            "{\n  \"version\": 1,\n  \"dndEnabled\": false\n}\n",
        )
        .unwrap();
        app.models.lock_session.apply_dnd_state(true);
        app.backend_poll_deadlines
            .insert("lockSession".to_string(), 900);
        app.poll_backend(1_000);
        assert!(!app.models.lock_session.dnd_enabled);
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[1],
            "\u{f0f3}"
        );

        std::fs::write(
            &state_path,
            "{\n  \"version\": 1,\n  \"dndEnabled\": true\n}\n",
        )
        .unwrap();
        app.models.lock_session.apply_dnd_state(false);
        app.open_panel_from_route("lockSession", PanelOrigin::Pointer, 3_000.0, false);
        assert!(app.models.lock_session.dnd_enabled);
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[1],
            "\u{f1f6}"
        );
    }

    #[test]
    fn hovering_another_applet_keeps_menu_pinned_panel_open() {
        for (pinned, menu_kind) in [("wifi", MenuKind::Wifi), ("bluetooth", MenuKind::Bluetooth)] {
            let mut app = volume_app(&format!("menu-pin-hover-{pinned}"));
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, pinned, 1_000);
            app.tick(1_300);
            assert_eq!(app.panel_hub.current(), Some(pinned));
            app.run_step_action(pinned, 3, 1_300);
            assert_eq!(app.menus.open, Some(menu_kind));
            assert_eq!(app.panel_hub.current(), Some(pinned));
            let (x, y) = point_for(&app, "volume");
            send_pointer(&mut app, PointerKind::Motion, x, y, 1_400);
            app.tick(1_500);
            assert_eq!(app.menus.open, Some(menu_kind), "menu stays open");
            assert_eq!(
                app.panel_hub.current(),
                Some(pinned),
                "hovering another applet keeps the pinned panel"
            );
            assert!(!app.live.panel.closing, "pinned panel does not close");
            assert_eq!(app.live.panel.name.as_deref(), Some(pinned));
            app.close_menu(1_600);
            app.tick(1_750);
            app.tick(1_900);
            assert!(!app.panel_hub.is_open());
            pointer_leave(&mut app, 1_950);
            pointer_enter(&mut app, "volume", 2_300);
            assert_eq!(
                app.panel_hub.current(),
                Some("volume"),
                "hover swap resumes after the menu closes"
            );
        }
    }

    #[test]
    fn dock_external_openers_and_hyprctl_route_through_injected_runner() {
        let mut app = app("external-runner");
        let fake = crate::runner::tests::FakeRunner::new();
        let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
            std::sync::Arc::new(fake.clone());
        app.external = external.clone();
        app.models.external = Some(external);
        let home = app.env.paths.home.clone();
        app.run_step_action("screengrab", 2, 1_000);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let calls = fake.calls();
            if let Some(call) = calls.iter().find(|call| call.program == "xdg-open") {
                let expected = home.join("Pictures/ScreenCaptures");
                assert_eq!(call.args, vec![expected.to_string_lossy().to_string()]);
                assert!(
                    call.args[0].starts_with(&home.to_string_lossy().to_string()),
                    "screengrab folder escaped the isolated home: {:?}",
                    call.args
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "screengrab opener never reached the fake runner"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.run_step_action("media", 1, 2_000);
        assert!(
            fake.calls().iter().any(|call| call.program == "hyprctl"),
            "media step did not use the injected runner"
        );
    }

    #[test]
    fn parked_overflow_recording_blink_pulses_the_caret() {
        let mut app = app("parked-blink");
        app.apply_overflow_mode(OverflowMode::Hide);
        app.models.screengrab.recording = true;
        app.models.screengrab.attention = true;
        app.models.screengrab.start_ms = Some(0.0);
        app.host_now_ms = 300;
        app.host_anchor_ms = 300;
        app.refresh_live_samples();
        let sample = app.samples.get("overflow").unwrap();
        let Some(crate::render::LiveVisual::Step(step)) = &sample.visual else {
            panic!("overflow step sample missing");
        };
        assert!(
            matches!(step.icon, crate::live::StepIcon::Overflow { recording_pulse: Some(pulse), .. } if pulse > 0.0)
        );

        app.apply_overflow_mode(OverflowMode::Show);
        app.row.set_applet_hidden("screengrab", false);
        app.row.cursor_enter("screengrab", 400.0);
        app.refresh_live_samples();
        let sample = app.samples.get("overflow").unwrap();
        let Some(crate::render::LiveVisual::Step(step)) = &sample.visual else {
            panic!("overflow step sample missing");
        };
        assert!(matches!(
            step.icon,
            crate::live::StepIcon::Overflow {
                recording_pulse: None,
                ..
            }
        ));
    }

    #[test]
    fn capture_hides_dock_waits_eighty_ms_and_restores_on_early_recorder_exit() {
        use std::sync::{Arc, Mutex};
        struct ScreengrabDomain {
            recording: Arc<Mutex<bool>>,
        }
        impl tinshell_applets::domains::Domain for ScreengrabDomain {
            fn name(&self) -> &'static str {
                "screengrab"
            }
            fn members(&self) -> &'static [&'static str] {
                &["isRecording", "startRecording", "stopRecording"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "isRecording" => Ok(serde_json::json!(*self.recording.lock().unwrap())),
                    "startRecording" => {
                        *self.recording.lock().unwrap() = true;
                        Ok(serde_json::Value::Null)
                    }
                    "stopRecording" => {
                        *self.recording.lock().unwrap() = false;
                        Ok(serde_json::Value::Null)
                    }
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        let mut app = app("capture-video");
        app.config
            .set_live("screengrab.showDock", serde_json::json!(false));
        app.sync_config();
        app.notify_command = std::path::PathBuf::from("/bin/true");
        let recording = Arc::new(Mutex::new(false));
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(ScreengrabDomain {
            recording: recording.clone(),
        }));
        app.backend = backend;
        assert!(matches!(
            app.run_capture("fullscreen", true, 0.0, false),
            crate::app::CaptureOutcome::Pending { video: true, .. }
        ));
        assert!(!app.row.is_dock_visible());
        app.tick(79);
        assert!(
            !*recording.lock().unwrap(),
            "recorder waits for the hide settle"
        );
        app.tick(80);
        assert!(*recording.lock().unwrap());
        assert!(app.models.screengrab.recording);
        assert!(
            !app.row.is_dock_visible(),
            "dock stays hidden while recording"
        );
        *recording.lock().unwrap() = false;
        app.tick(600);
        assert!(app.row.is_dock_visible(), "dead recorder restores the dock");
        assert!(!app.models.screengrab.recording);
    }

    #[test]
    fn menu_spinner_rotates_on_frame_deadlines_and_changes_menu_fingerprint() {
        let mut app = app("menu-spin");
        app.menus.open = Some(MenuKind::Wifi);
        app.models.wifi.enabled = true;
        app.models.wifi.connecting = Some("FixtureNet".to_string());
        app.sync_open_menu_panel();
        app.update_menu_spinner(0);
        app.refresh_live_samples();
        let start_angle = app.menu_spinner.angle();
        let start_fp = app.menu_fingerprint;
        assert!(start_angle > 0.0);
        let deadline = app.next_deadline_ms().expect("spinner frame deadline");
        assert!(deadline <= 17, "unexpected deadline {deadline}");
        app.tick(16);
        assert!(app.menu_spinner.angle() > start_angle);
        assert_ne!(app.menu_fingerprint, start_fp);
        app.models.wifi.connecting = None;
        app.tick(32);
        assert!(app.menu_spinner.is_active(), "ease-back still runs");
        app.tick(400);
        assert_eq!(app.menu_spinner.angle(), 0.0);
        assert!(!app.menu_spinner.is_active());
    }

    #[test]
    fn screengrab_settings_pointer_hover_tracks_every_option_row() {
        let mut app = app("settings-hover");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        let clickable: Vec<usize> = app
            .live_menu_model()
            .unwrap()
            .bindings
            .iter()
            .enumerate()
            .filter(|(_, binding)| binding.body.is_some() || binding.trailing.is_some())
            .map(|(index, _)| index)
            .collect();
        assert!(clickable.len() >= 10, "settings menu exposes option rows");
        for (step, index) in clickable.into_iter().enumerate() {
            scroll_menu_to_row(&mut app, index);
            let (x, y) = menu_row_point(&app, index);
            menu_motion(&mut app, x, y, 1_000 + step as u64 * 20);
            assert_eq!(app.menus.hovered_row, Some(index), "pointer row {index}");
            let model = app.live_menu_model().expect("settings model");
            assert!(model.rows[index].hovered, "row {index} glow flag");
        }
    }

    #[test]
    fn screengrab_settings_row_after_save_folder_glows_without_scrolling() {
        let mut app = app("settings-row-after-save-folder");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.menus.scroll = 0.0;
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        let model = app.live_menu_model().expect("settings model");
        let save_folder = model
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::Entry { .. }))
            .expect("save folder entry row");
        let option = save_folder + 1;
        assert!(
            matches!(model.rows[option].kind, crate::menu::RowKind::Menu { .. }),
            "clickable option row follows the save folder entry"
        );
        let plain = render_menu_frame(&mut app, 2.0);
        let (x0, y0) = menu_row_point(&app, save_folder);
        menu_motion(&mut app, x0, y0, 1_000);
        assert_eq!(app.menus.hovered_row, Some(save_folder));
        let entry_frame = render_menu_frame(&mut app, 2.0);
        let (x1, y1) = menu_row_point(&app, option);
        menu_motion(&mut app, x1, y1, 1_020);
        assert_eq!(app.menus.hovered_row, Some(option));
        let model = app.live_menu_model().expect("settings model");
        assert!(model.rows[option].hovered, "row after save folder hovered");
        assert!(!model.rows[save_folder].hovered);
        let option_frame = render_menu_frame(&mut app, 2.0);
        assert_ne!(option_frame, plain, "option row changes painted pixels");
        assert_ne!(option_frame, entry_frame, "option row paints its own glow");
    }

    #[test]
    fn overflowing_menus_scroll_by_wheel_and_paint_thin_scrollbar() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut wifi = long_wifi_menu_app("menu-wheel-wifi");
        let mut bluetooth = app("menu-wheel-bluetooth");
        bluetooth.backend = fake_menu_backend(&calls);
        bluetooth.menus.open = Some(MenuKind::Bluetooth);
        bluetooth.models.bluetooth.enabled = true;
        bluetooth.models.bluetooth.devices = (0..10)
            .map(|index| crate::menu::BtDevice {
                path: format!("/dev/device{index}"),
                name: format!("Device{index}"),
                icon: "audio-headset".into(),
                connected: false,
                paired: true,
                trusted: true,
            })
            .collect();
        bluetooth.menus.panel_rect = None;
        bluetooth.sync_open_menu_panel();
        bluetooth.register_window(WindowId(9), DockWindowRole::Menu);
        let mut settings = app("menu-wheel-settings");
        settings.backend = fake_menu_backend(&calls);
        settings.menus.open = Some(MenuKind::ScreengrabSettings);
        settings.sync_open_menu_panel();
        settings.register_window(WindowId(9), DockWindowRole::Menu);

        for app in [&mut wifi, &mut bluetooth, &mut settings] {
            app.backend_poll_deadlines
                .insert("wifiMenu".to_string(), u64::MAX / 2);
            app.backend_poll_deadlines
                .insert("bluetoothMenu".to_string(), u64::MAX / 2);
            app.refresh_live_samples();
            let model = app.live_menu_model().expect("menu model");
            assert!(model.rows.len() > app.typed_config.appearance.menu.max_rows);
            let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
            let clip_top = panel.y + crate::menu::MENU_PAD;
            let right = panel.x + panel.width - crate::menu::MENU_PAD;
            let before = render_menu_frame(app, 2.0);
            let fingerprint = app.menu_fingerprint;
            menu_motion(app, right - 1.0, clip_top + 20.0, 1_000);
            assert_eq!(
                app.menu_fingerprint, fingerprint,
                "proximity starts the 160 ms transition before the first frame"
            );
            let deadline = app
                .menus
                .scrollbar
                .next_deadline_ms(1_000.0, app.typed_config.timing.framerate)
                .expect("scrollbar frame deadline");
            assert!(
                deadline > 1_000.0 && deadline <= 1_032.0,
                "deadline {deadline}"
            );
            let host_deadline = app.next_deadline_ms().expect("host deadline");
            assert!(host_deadline <= deadline.ceil() as u64);
            app.tick(deadline.ceil() as u64);
            assert!(app.menus.scrollbar.factor() > 0.0);
            assert_ne!(
                app.menu_fingerprint, fingerprint,
                "proximity transition advances the menu fingerprint"
            );
            let transition_frame = render_menu_frame(app, 2.0);
            assert_eq!(
                transition_frame, before,
                "proximity keeps the shared thin scrollbar strip"
            );
            app.tick(1_200);
            assert!(app.menus.scrollbar.factor() >= 0.999);
            assert!(
                app.menus
                    .scrollbar
                    .next_deadline_ms(1_200.0, app.typed_config.timing.framerate)
                    .is_none(),
                "settled scrollbar schedules no idle frames"
            );
            let state = crate::menu::menu_scroll_state(&model.rows, panel, app.menus.scroll);
            let layout = app
                .menus
                .scrollbar
                .layout(panel, &state)
                .expect("overflow scrollbar visible");
            assert_eq!(
                layout.thumb.width,
                tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH,
                "shared dock menu scrollbar paints only the thin strip"
            );
            let thumb_mid = tinshell_draw::Point::new(
                layout.thumb.x + layout.thumb.width / 2.0,
                layout.thumb.y + layout.thumb.height / 2.0,
            );
            assert_eq!(
                app.menus.scrollbar.hit_test(panel, &state, thumb_mid),
                None,
                "shared dock menu scrollbar stays visual-only"
            );
            app.handle_window_event(
                &WindowEvent::Pointer {
                    window: WindowId(9),
                    kind: PointerKind::Axis { dx: 0.0, dy: 90.0 },
                    source: RuntimeInputSource::Pointer,
                    x: panel.x + crate::menu::MENU_PAD + 40.0,
                    y: clip_top + 20.0,
                    modifiers: Default::default(),
                    serial: None,
                },
                1_300,
            );
            assert!(app.menus.scroll > 0.0, "wheel scrolls the overflowing menu");
            app.tick(1_500);
            assert!(app.menus.scrollbar.factor() <= 0.001);
            assert!(
                app.menus
                    .scrollbar
                    .next_deadline_ms(1_500.0, app.typed_config.timing.framerate)
                    .is_none(),
                "idle open menu schedules no scrollbar frames"
            );
            assert_ne!(
                render_menu_frame(app, 2.0),
                transition_frame,
                "wheel scroll changes the painted rows and thumb"
            );
            menu_leave(app, 1_500);
            app.tick(1_660);
            assert!(app.menus.scrollbar.factor() <= 0.001);
        }
    }

    #[test]
    fn dock_menu_scrollbar_never_intercepts_item_clicks_and_closed_menu_stays_idle() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut app = app("menu-scrollbar-hit");
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("settings model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let mut target = None;
        for (index, binding) in model.bindings.iter().enumerate().take(3) {
            if binding.body.is_some() || binding.trailing.is_some() {
                target = Some(index);
                break;
            }
        }
        let index = target.expect("clickable row near the top");
        let (_row_x, y) = menu_row_point(&app, index);
        let click_x = panel.right() - 11.0;
        menu_motion(&mut app, click_x, y, 1_000);
        app.tick(1_200);
        assert!(app.menus.scrollbar.factor() >= 0.999);
        let state = crate::menu::menu_scroll_state(&model.rows, panel, app.menus.scroll);
        let layout = app
            .menus
            .scrollbar
            .layout(panel, &state)
            .expect("overflow scrollbar visible");
        assert_eq!(
            layout.thumb.width,
            tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH
        );
        assert!(
            click_x < layout.thumb.x,
            "row click stays beside the thin scrollbar strip"
        );
        let thumb_mid = tinshell_draw::Point::new(
            layout.thumb.x + layout.thumb.width / 2.0,
            layout.thumb.y + layout.thumb.height / 2.0,
        );
        assert!(
            app.menus
                .scrollbar
                .hit_test(panel, &state, thumb_mid)
                .is_none()
        );
        menu_press(&mut app, click_x, y, 1_220);
        assert_eq!(app.menus.hovered_row, Some(index));
        assert!(
            app.menus.edit.is_some(),
            "row click beside the visual scrollbar still reaches the item"
        );
        app.menus.close();
        app.refresh_live_samples();
        let closed_fp = app.menu_fingerprint;
        assert_eq!(closed_fp, crate::app::MENU_CLOSED_FINGERPRINT);
        assert!(!app.menus.scrollbar.is_animating());
        assert_eq!(app.menus.scrollbar.factor(), 0.0);
        assert!(!app.menu_scrollbar_enabled());
        app.tick(1_400);
        app.tick(1_416);
        assert_eq!(app.menu_fingerprint, closed_fp);
        assert_eq!(app.menus.scrollbar.factor(), 0.0);
    }

    #[test]
    fn dock_menu_touchpad_flick_glides_and_wheel_stays_stepwise() {
        let mut app = long_wifi_menu_app("menu-flick-scroll");
        app.backend_poll_deadlines
            .insert("wifiMenu".to_string(), u64::MAX / 2);
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("menu model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let x = panel.x + crate::menu::MENU_PAD + 40.0;
        let y = clip_top + 20.0;
        let max_scroll = {
            let state = crate::menu::menu_scroll_state(&model.rows, panel, 0.0);
            state.max_offset()
        };
        assert!(max_scroll >= 100.0, "long menu max scroll {max_scroll}");
        let scroll_event = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: tinshell_app::AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        app.handle_window_event(&scroll_event(40.0, false, 1_000), 1_000);
        app.handle_window_event(&scroll_event(40.0, false, 1_016), 1_016);
        let immediate = app.menus.scroll;
        assert!(
            immediate >= 79.0,
            "touchpad samples scroll immediately: {immediate}"
        );
        let before_coast_fp = app.menu_fingerprint;
        app.handle_window_event(&scroll_event(0.0, true, 1_032), 1_032);
        assert!(app.menus.flick.is_coasting());
        let flick_deadline = app
            .menus
            .flick
            .next_deadline_ms(1_032.0, app.typed_config.timing.framerate)
            .expect("flick deadline");
        let host_deadline = app.next_deadline_ms().expect("host flick deadline");
        assert!(host_deadline <= flick_deadline.ceil() as u64);
        app.tick(flick_deadline.ceil() as u64);
        let glided = app.menus.scroll;
        assert!(glided > immediate, "flick glides {glided} from {immediate}");
        assert!(glided <= max_scroll);
        assert_ne!(app.menu_fingerprint, before_coast_fp);
        for _ in 0..60 {
            let Some(next) = app
                .menus
                .flick
                .next_deadline_ms(app.host_now_ms as f64, app.typed_config.timing.framerate)
            else {
                break;
            };
            app.tick(next.ceil() as u64);
            assert!(app.menus.scroll <= max_scroll);
        }
        assert!(!app.menus.flick.is_active());

        app.menus.scroll = 0.0;
        app.refresh_live_samples();
        app.handle_window_event(&scroll_event(40.0, false, 1_500), 1_500);
        app.handle_window_event(&scroll_event(40.0, false, 1_516), 1_516);
        app.handle_window_event(&scroll_event(0.0, true, 1_532), 1_532);
        app.tick(1_548);
        let gliding = app.menus.scroll;
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Axis { dx: 0.0, dy: 15.0 },
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            1_548,
        );
        let stepped = app.menus.scroll;
        assert!(
            (stepped - (gliding + 15.0).min(max_scroll)).abs() < 1e-6,
            "wheel stays discrete: {gliding} -> {stepped}"
        );
        app.tick(1_564);
        assert!(app.menus.scroll == stepped, "wheel cancels flick glide");

        app.menus.scroll = 0.0;
        app.refresh_live_samples();
        app.handle_window_event(&scroll_event(40.0, false, 1_800), 1_800);
        app.handle_window_event(&scroll_event(40.0, false, 1_816), 1_816);
        app.handle_window_event(&scroll_event(0.0, true, 1_832), 1_832);
        let margin_x = panel.x + 1.0;
        let margin_y = panel.y + 1.0;
        menu_press(&mut app, margin_x, margin_y, 1_832);
        assert!(!app.menus.flick.is_active() && !app.menus.flick.is_coasting());
        let held = app.menus.scroll;
        app.tick(1_848);
        assert!(app.menus.scroll == held, "press cancels flick glide");

        app.handle_window_event(&scroll_event(40.0, false, 1_900), 1_900);
        app.handle_window_event(&scroll_event(40.0, false, 1_916), 1_916);
        app.handle_window_event(&scroll_event(0.0, true, 1_932), 1_932);
        menu_leave(&mut app, 1_932);
        assert!(!app.menus.flick.is_active() && !app.menus.flick.is_coasting());
        let left = app.menus.scroll;
        app.tick(1_948);
        assert!(app.menus.scroll == left, "leave cancels flick glide");

        app.menus.scroll = 0.0;
        app.refresh_live_samples();
        app.handle_window_event(&scroll_event(200.0, false, 2_000), 2_000);
        app.handle_window_event(&scroll_event(0.0, true, 2_016), 2_016);
        assert!(app.menus.scroll == max_scroll);
        app.tick(2_032);
        assert!(app.menus.scroll == max_scroll);
        assert!(
            app.menus
                .flick
                .next_deadline_ms(2_032.0, app.typed_config.timing.framerate)
                .is_none(),
            "clamping stops the flick deadline"
        );
    }

    #[test]
    fn dock_menu_fractional_drag_tracks_raw_deltas_and_coasts_monotonically() {
        let mut app = long_wifi_menu_app("menu-flick-timeline");
        app.backend_poll_deadlines
            .insert("wifiMenu".to_string(), u64::MAX / 2);
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("menu model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let x = panel.x + crate::menu::MENU_PAD + 40.0;
        let y = clip_top + 20.0;
        let max_scroll = crate::menu::menu_scroll_state(&model.rows, panel, 0.0).max_offset();
        assert!(max_scroll > 100.0);
        let scroll_event = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: tinshell_app::AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        let frame_delta = 3.25;
        let mut raw = 0.0;
        let mut timestamp = 1_000u64;
        for _ in 0..10 {
            app.handle_window_event(&scroll_event(frame_delta, false, timestamp), timestamp);
            raw += frame_delta;
            assert!(
                (app.menus.scroll - raw).abs() < 1e-9,
                "menu drag {} != raw {raw}",
                app.menus.scroll
            );
            timestamp += 16;
        }
        let release = timestamp + 8;
        app.handle_window_event(&scroll_event(0.0, true, release), release);
        let at_lift = app.menus.scroll;
        assert!((at_lift - raw).abs() < 1e-9, "stop frame moved menu");
        let mut steps = Vec::new();
        let mut now = release;
        let mut previous = at_lift;
        while let Some(deadline) = app
            .menus
            .flick
            .next_deadline_ms(now as f64, app.typed_config.timing.framerate)
        {
            if steps.len() > 300 {
                break;
            }
            now = deadline.ceil().max(now as f64) as u64;
            app.tick(now);
            let offset = app.menus.scroll;
            steps.push(offset - previous);
            previous = offset;
        }
        assert!(steps.len() > 4, "menu coast too fast: {steps:?}");
        let per_frame = (frame_delta / 16.0) * (1000.0 / 60.0);
        assert!(steps[0] > 0.0 && steps[0] <= per_frame + 1e-6);
        for pair in steps.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-9,
                "dock menu coast accelerated: {pair:?}"
            );
        }
        assert!(!app.menus.flick.is_active());
    }

    #[test]
    fn password_eye_hover_tracks_only_direct_pointer_overlap() {
        let mut app = long_wifi_menu_app("menu-eye-hover");
        app.models.wifi.password_for = Some("Cafe0".into());
        app.models.wifi.password_buffer.set_text("");
        app.models.wifi.password_visible = false;
        app.sync_open_menu_panel();
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("menu model");
        let index = model
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
            .expect("password row");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_width = app.menu_row_width(model.rows.len(), panel);
        let row_rect = tinshell_draw::Rect::new(
            panel.x + crate::menu::MENU_PAD,
            panel.y + crate::menu::MENU_PAD + index as f64 * crate::menu::ROW_HEIGHT
                - app.menus.scroll,
            row_width,
            crate::menu::ROW_HEIGHT,
        );
        let eye = crate::menu::password_eye_rect(row_rect, &app.typed_config);
        let body = (
            row_rect.x + 40.0,
            row_rect.y + crate::menu::ROW_HEIGHT / 2.0,
        );
        let eye_point = (eye.x + eye.width / 2.0, eye.y + eye.height / 2.0);

        menu_motion(&mut app, body.0, body.1, 1_000);
        assert_eq!(app.menus.hovered_row, Some(index));
        assert_eq!(app.menus.hovered_eye_row, None);
        let body_frame = render_menu_frame(&mut app, 2.0);
        let body_fp = app.menu_fingerprint;
        let body_eye_hover = app.live_menu_model().unwrap().rows.iter().any(|row| {
            matches!(
                row.kind,
                crate::menu::RowKind::PasswordEntry {
                    eye_hovered: true,
                    ..
                }
            )
        });
        assert!(!body_eye_hover);

        menu_motion(&mut app, eye_point.0, eye_point.1, 1_020);
        assert_eq!(app.menus.hovered_row, Some(index));
        assert_eq!(app.menus.hovered_eye_row, Some(index));
        assert_ne!(app.menu_fingerprint, body_fp);
        let eye_frame = render_menu_frame(&mut app, 2.0);
        assert_ne!(eye_frame, body_frame, "eye hover changes eye paint only");
        let eye_eye_hover = app.live_menu_model().unwrap().rows.iter().any(|row| {
            matches!(
                row.kind,
                crate::menu::RowKind::PasswordEntry {
                    eye_hovered: true,
                    ..
                }
            )
        });
        assert!(eye_eye_hover);

        menu_motion(&mut app, body.0, body.1, 1_040);
        assert_eq!(app.menus.hovered_eye_row, None);
        assert_eq!(
            render_menu_frame(&mut app, 2.0),
            body_frame,
            "row hover leaves the eye glyph at rest"
        );
        menu_leave(&mut app, 1_060);
        assert_eq!(app.menus.hovered_eye_row, None);
    }

    #[test]
    fn menu_inline_entry_clicks_place_caret_and_drag_selects() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut app = app("menu-entry-caret");
        app.backend = fake_menu_backend(&calls);
        app.typed_config.screengrab.dir = "abcdef".to_string();
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        app.register_window(WindowId(9), DockWindowRole::Menu);
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("settings model");
        let row = model
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::Entry { .. }))
            .expect("inline entry row");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
        let label = match &model.rows[row].kind {
            crate::menu::RowKind::Entry { label, .. } => label.clone(),
            _ => unreachable!(),
        };
        let (_surface, cr) = tinshell_draw::Canvas::new_surface(8, 8).unwrap();
        let canvas = tinshell_draw::Canvas::new(&cr);
        let y = row_rect.y + row_rect.height / 2.0;
        let x2 = crate::menu::inline_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            &label,
            "abcdef",
            None,
            2,
        );
        menu_press(&mut app, x2, y, 1_000);
        let edit = app.menus.edit.as_ref().expect("inline edit started");
        assert_eq!(edit.field, crate::menu::ScreengrabField::Dir);
        assert_eq!(edit.buffer.cursor(), 2);
        assert_eq!(
            app.menus.text_drag,
            Some(crate::menu::MenuTextDrag {
                target: crate::menu::MenuTextTarget::Entry(crate::menu::ScreengrabField::Dir),
                row,
            })
        );

        let x5 = crate::menu::inline_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            &label,
            "abcdef",
            Some(2),
            5,
        );
        menu_motion(&mut app, x5, y, 1_010);
        let edit = app.menus.edit.as_ref().expect("inline edit");
        assert_eq!(edit.buffer.selection(), Some((2, 5)));
        menu_release(&mut app, x5, y, 1_020);
        assert!(app.menus.text_drag.is_none());
        assert_eq!(
            app.menus.edit.as_ref().unwrap().buffer.selection(),
            Some((2, 5))
        );

        let field =
            crate::menu::inline_entry_field_rect(&canvas, &app.typed_config, row_rect, &label);
        menu_press(&mut app, field.x + field.width + 8.0, y, 1_030);
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.cursor(), 6);
        menu_release(&mut app, field.x + field.width + 8.0, y, 1_040);
        menu_press(&mut app, field.x - 4.0, y, 1_050);
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.cursor(), 0);
        menu_release(&mut app, field.x - 4.0, y, 1_060);

        let long = "a".repeat(160);
        app.typed_config.screengrab.dir = long.clone();
        if let Some(edit) = app.menus.edit.as_mut() {
            edit.buffer.set_text(long.clone());
        }
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("settings model");
        let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
        let end = crate::menu::inline_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            &label,
            &long,
            Some(160),
            160,
        );
        menu_press(&mut app, end, y, 1_070);
        assert_eq!(app.menus.edit.as_ref().unwrap().buffer.cursor(), 160);
        menu_release(&mut app, end, y, 1_080);
    }

    #[test]
    fn menu_password_entry_clicks_place_caret_drag_and_eye_still_toggles() {
        use tinshell_draw::Rect;
        let mut app = long_wifi_menu_app("menu-password-caret");
        app.models.wifi.password_for = Some("Cafe0".into());
        app.models.wifi.password_buffer.set_text("secret");
        app.models.wifi.password_visible = false;
        app.models.wifi.password_buffer.set_cursor(6);
        app.models.wifi.password_buffer.move_cursor_to(6, true);
        app.sync_open_menu_panel();
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("wifi model");
        let row = model
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
            .expect("password row");
        scroll_menu_to_row(&mut app, row);
        app.sync_open_menu_panel();
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("wifi model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
        let (_surface, cr) = tinshell_draw::Canvas::new_surface(8, 8).unwrap();
        let canvas = tinshell_draw::Canvas::new(&cr);
        let y = row_rect.y + row_rect.height / 2.0;
        let field = crate::menu::password_entry_field_rect(row_rect, &app.typed_config);
        let x2 = crate::menu::password_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            "secret",
            false,
            Some(6),
            2,
        );
        menu_press(&mut app, x2, y, 1_000);
        assert_eq!(app.models.wifi.password_buffer.cursor(), 2);
        assert_eq!(
            app.menus.text_drag,
            Some(crate::menu::MenuTextDrag {
                target: crate::menu::MenuTextTarget::Password,
                row,
            })
        );
        let x5 = crate::menu::password_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            "secret",
            false,
            Some(2),
            5,
        );
        menu_motion(&mut app, x5, y, 1_010);
        assert_eq!(app.models.wifi.password_buffer.selection(), Some((2, 5)));
        menu_release(&mut app, x5, y, 1_020);
        assert!(app.menus.text_drag.is_none());
        assert_eq!(app.models.wifi.password_buffer.selection(), Some((2, 5)));

        menu_press(&mut app, field.x + field.width + 8.0, y, 1_030);
        assert_eq!(app.models.wifi.password_buffer.cursor(), 6);
        menu_release(&mut app, field.x + field.width + 8.0, y, 1_040);
        menu_press(&mut app, field.x - 4.0, y, 1_050);
        assert_eq!(app.models.wifi.password_buffer.cursor(), 0);
        menu_release(&mut app, field.x - 4.0, y, 1_060);

        let eye = crate::menu::password_eye_rect(row_rect, &app.typed_config);
        let eye_point = (eye.x + eye.width / 2.0, eye.y + eye.height / 2.0);
        let previous_cursor = app.models.wifi.password_buffer.cursor();
        menu_press(&mut app, eye_point.0, eye_point.1, 1_070);
        assert!(app.models.wifi.password_visible);
        assert!(app.menus.text_drag.is_none());
        assert_eq!(app.models.wifi.password_buffer.cursor(), previous_cursor);
        menu_release(&mut app, eye_point.0, eye_point.1, 1_080);
        let model = app.live_menu_model().expect("wifi model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_rect: Rect = app.menu_row_rect(model.rows.len(), panel, row);
        let x4 = crate::menu::password_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            "secret",
            true,
            Some(0),
            4,
        );
        menu_press(&mut app, x4, y, 1_090);
        assert_eq!(app.models.wifi.password_buffer.cursor(), 4);
        menu_release(&mut app, x4, y, 1_100);

        let long = "z".repeat(160);
        app.models.wifi.password_buffer.set_text(long.clone());
        app.models.wifi.password_visible = false;
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("wifi model");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
        let end = crate::menu::password_entry_char_x(
            &canvas,
            &app.typed_config,
            row_rect,
            &long,
            false,
            Some(160),
            160,
        );
        let click_x = end.min(row_rect.x + row_rect.width - crate::menu::ROW_R - 40.0);
        menu_press(&mut app, click_x, y, 1_110);
        assert!(app.models.wifi.password_buffer.cursor() > 0);
        menu_release(&mut app, click_x, y, 1_120);
    }

    #[test]
    fn opening_and_closing_menu_changes_only_menu_fingerprint() {
        let mut app = app("menu-only");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("top-right");
        app.sync_model_visibility();
        for _ in 0..64 {
            app.tick(100);
        }
        let closed = app.scene_window_fingerprints();
        app.menus.open = Some(MenuKind::Wifi);
        app.refresh_live_samples();
        let open = app.scene_window_fingerprints();
        assert_eq!(open[0], closed[0]);
        assert_ne!(open[1].1, closed[1].1);
        assert_eq!(open[2], closed[2]);
        app.close_menu(100);
        app.menus.tick(100.0 + app.typed_config.timing.menu_fade);
        app.refresh_live_samples();
        let closed_again = app.scene_window_fingerprints();
        assert_eq!(closed_again, closed);
    }

    #[test]
    fn menu_fade_in_and_out_follow_configured_timing() {
        let mut app = app("menu-fade-timeline");
        app.backend = tinshell_applets::Backend::empty();
        let duration = app.typed_config.timing.menu_fade;
        assert_eq!(duration, 180.0);
        let opened = app.menus.toggle_at(
            MenuKind::ScreengrabSettings,
            &app.typed_config,
            1,
            320.0,
            1_000.0,
        );
        assert!(opened);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert_eq!(app.menus.closing, None);
        assert!(app.menus.panel_rect.is_some());
        assert_eq!(app.menus.opacity(1_000.0), 0.0);
        let mid = 1_000.0 + duration / 2.0;
        assert!((app.menus.opacity(mid) - crate::fade::ease_out_cubic(0.5)).abs() < 1e-12);
        let end = 1_000.0 + duration;
        assert_eq!(app.menus.opacity(end), 1.0);
        assert!(!app.menus.is_fading(end));

        app.menus.scroll = 32.0;
        app.close_menu(end as u64);
        assert_eq!(app.menus.open, None);
        assert_eq!(app.menus.closing, Some(MenuKind::ScreengrabSettings));
        assert_eq!(app.menus.opacity(end), 1.0);
        assert_eq!(app.menus.scroll, 32.0);
        let close_mid = end + duration / 2.0;
        assert!(
            (app.menus.opacity(close_mid) - (1.0 - crate::fade::ease_out_cubic(0.5))).abs() < 1e-12
        );
        assert_eq!(app.menus.opacity(end + duration), 0.0);
        assert!(app.menus.panel_rect.is_some());
        app.tick((end + duration) as u64);
        assert_eq!(app.menus.active_kind(), None);
        assert_eq!(app.menus.closing, None);
        assert_eq!(app.menus.panel_rect, None);
        assert_eq!(app.menus.scroll, 0.0);
        assert_eq!(app.menus.opacity(end + duration), 0.0);
        assert!(!app.menus.is_fading(end + duration));
    }

    #[test]
    fn menu_fade_reopen_and_switch_keep_current_opacity() {
        let mut app = app("menu-fade-reopen");
        app.backend = tinshell_applets::Backend::empty();
        let duration = app.typed_config.timing.menu_fade;
        let open_at = 1_000.0;
        assert!(app.menus.toggle_at(
            MenuKind::ScreengrabSettings,
            &app.typed_config,
            1,
            320.0,
            open_at,
        ));
        let mid = open_at + duration / 2.0;
        let before_close = app.menus.opacity(mid);
        assert!((before_close - crate::fade::ease_out_cubic(0.5)).abs() < 1e-12);
        app.close_menu(mid as u64);
        assert_eq!(app.menus.closing, Some(MenuKind::ScreengrabSettings));

        let close_mid = mid + duration / 2.0;
        let before_reopen = app.menus.opacity(close_mid);
        assert!((before_reopen - before_close * 0.125).abs() < 1e-12);
        assert!(app.menus.toggle_at(
            MenuKind::ScreengrabSettings,
            &app.typed_config,
            1,
            320.0,
            close_mid,
        ));
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert_eq!(app.menus.closing, None);
        assert_eq!(
            app.menus.opacity(close_mid),
            before_reopen,
            "reopen must not snap opacity to zero"
        );
        let reopen_mid = close_mid + duration / 2.0;
        let expected = before_reopen + (1.0 - before_reopen) * crate::fade::ease_out_cubic(0.5);
        assert!((app.menus.opacity(reopen_mid) - expected).abs() < 1e-12);
        assert_eq!(app.menus.opacity(close_mid + duration), 1.0);

        let close_at = close_mid + duration;
        app.close_menu(close_at as u64);
        let switch_mid = close_at + duration / 2.0;
        let before_switch = app.menus.opacity(switch_mid);
        assert!((before_switch - 0.125).abs() < 1e-12);
        assert!(app.menus.toggle_at(
            MenuKind::Bluetooth,
            &app.typed_config,
            1,
            app.typed_config.appearance.menu.width,
            switch_mid,
        ));
        assert_eq!(app.menus.open, Some(MenuKind::Bluetooth));
        assert_eq!(app.menus.closing, None);
        assert_eq!(app.menus.opacity(switch_mid), before_switch);
        let switched_mid = switch_mid + duration / 2.0;
        let switched_expected =
            before_switch + (1.0 - before_switch) * crate::fade::ease_out_cubic(0.5);
        assert!((app.menus.opacity(switched_mid) - switched_expected).abs() < 1e-12);
        assert_eq!(app.menus.opacity(switch_mid + duration), 1.0);

        let settled_at = switch_mid + duration;
        assert!(app.menus.toggle_at(
            MenuKind::ScreengrabSettings,
            &app.typed_config,
            1,
            320.0,
            settled_at,
        ));
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert_eq!(app.menus.opacity(settled_at), 1.0);
        assert!(!app.menus.is_fading(settled_at));
        assert!(
            app.menus
                .next_frame_ms(settled_at, app.typed_config.timing.framerate)
                .is_none()
        );
    }

    #[test]
    fn menu_fade_schedules_frame_deadlines_and_settles_idle() {
        let mut app = app("menu-fade-deadlines");
        app.backend = tinshell_applets::Backend::empty();
        let duration = app.typed_config.timing.menu_fade;
        let start = 1_000u64;
        app.tick_with_clock(start, Some(DialTime::fixed(8, 0, 0)));
        assert!(app.menus.toggle_at(
            MenuKind::ScreengrabSettings,
            &app.typed_config,
            1,
            320.0,
            start as f64,
        ));
        let first = app.next_deadline_ms().expect("open fade deadline");
        assert!(first > start && first <= start + 17, "unexpected {first}");
        let open_end = start + duration as u64;
        let mut now = start;
        let mut frames = 0usize;
        while now < open_end {
            let next = app.next_deadline_ms().expect("open fade frame deadline");
            assert!(
                next > now,
                "open deadline {next} did not advance past {now}"
            );
            now = next.min(open_end);
            app.tick(now);
            frames += 1;
        }
        assert!(frames >= 8, "expected frame-paced open fade, got {frames}");
        assert_eq!(app.menus.opacity(open_end as f64), 1.0);
        assert!(!app.menus.is_fading(open_end as f64));
        assert!(
            app.menus
                .next_frame_ms(open_end as f64, app.typed_config.timing.framerate)
                .is_none()
        );

        app.close_menu(open_end);
        let first_close = app.next_deadline_ms().expect("close fade deadline");
        assert!(
            first_close > open_end && first_close <= open_end + 17,
            "unexpected {first_close}"
        );
        let close_end = open_end + duration as u64;
        let mut now = open_end;
        let mut close_frames = 0usize;
        while now < close_end {
            let next = app.next_deadline_ms().expect("close fade frame deadline");
            assert!(
                next > now,
                "close deadline {next} did not advance past {now}"
            );
            now = next.min(close_end);
            app.tick(now);
            close_frames += 1;
        }
        assert!(
            close_frames >= 8,
            "expected frame-paced close fade, got {close_frames}"
        );
        assert_eq!(app.menus.active_kind(), None);
        assert_eq!(app.menus.closing, None);
        assert!(!app.menus.is_fading(close_end as f64));
        assert!(
            app.menus
                .next_frame_ms(close_end as f64, app.typed_config.timing.framerate)
                .is_none()
        );
        assert!(
            app.next_deadline_ms()
                .is_none_or(|deadline| deadline > close_end),
            "menu fade must leave no running deadline"
        );
    }

    #[test]
    fn menu_fade_input_region_and_pointer_clicks_follow_open_and_close() {
        let mut app = app("menu-fade-input");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.register_window(WindowId(9), DockWindowRole::Menu);
        app.tick(0);
        assert!(app.menus.toggle_at(
            MenuKind::ScreengrabSettings,
            &app.typed_config,
            1,
            320.0,
            0.0,
        ));
        app.sync_open_menu_panel();
        let panel = app.menus.panel_rect.expect("open menu panel");
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        let region = bindings[1].input_region.as_ref().unwrap();
        assert!(
            region.contains(panel.x.round() as i32 + 1, panel.y.round() as i32 + 1),
            "open fade menu keeps its panel input region"
        );
        let save_folder = app
            .live_menu_model()
            .unwrap()
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::Entry { .. }))
            .expect("save folder entry row");
        let option = save_folder + 1;
        let (x, y) = menu_row_point(&app, save_folder);
        menu_motion(&mut app, x, y, 90);
        assert_eq!(app.menus.hovered_row, Some(save_folder));
        menu_press(&mut app, x, y, 90);
        assert!(
            app.menus.edit.is_some(),
            "open fade menu accepts pointer clicks"
        );
        let (option_x, option_y) = menu_row_point(&app, option);
        app.menus.edit = None;

        app.close_menu(90);
        assert_eq!(app.menus.open, None);
        assert_eq!(app.menus.closing, Some(MenuKind::ScreengrabSettings));
        assert!(app.menus.opacity(90.0) > 0.0);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert!(
            bindings[1]
                .input_region
                .as_ref()
                .is_some_and(InputRegion::is_empty),
            "closing ghost clears the menu input region"
        );
        let hovered = app.menus.hovered_row;
        menu_press(&mut app, x, y, 100);
        assert!(
            app.menus.edit.is_none(),
            "closing fade menu ignores pointer clicks"
        );
        menu_motion(&mut app, option_x, option_y, 100);
        assert_eq!(
            app.menus.hovered_row, hovered,
            "closing fade menu ignores pointer hover"
        );
        app.tick(90 + app.typed_config.timing.menu_fade as u64);
        assert_eq!(app.menus.active_kind(), None);
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert!(
            bindings[1]
                .input_region
                .as_ref()
                .is_some_and(InputRegion::is_empty)
        );
    }

    #[test]
    fn all_menu_kinds_render_fade_opacity_and_settle_blank() {
        for kind in [
            MenuKind::Wifi,
            MenuKind::Bluetooth,
            MenuKind::ScreengrabCapture,
            MenuKind::ScreengrabSettings,
        ] {
            let mut app = app(&format!("menu-fade-render-{}", kind.label()));
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            app.backend = fake_menu_backend(&calls);
            let duration = app.typed_config.timing.menu_fade;
            app.tick(1_000);
            let natural = if kind == MenuKind::ScreengrabCapture {
                142.0
            } else if kind == MenuKind::ScreengrabSettings {
                320.0
            } else {
                app.typed_config.appearance.menu.width
            };
            assert!(
                app.menus
                    .toggle_at(kind, &app.typed_config, 1, natural, 1_000.0,)
            );
            app.sync_open_menu_panel();
            let (width, height) = if kind == MenuKind::ScreengrabCapture {
                (142u32, 40u32)
            } else {
                menu_extent(&app)
            };
            let render_alpha = |app: &mut DockApp| {
                let mut surface = app
                    .render_window("menu", width.max(1), height.max(1), 1.0)
                    .unwrap();
                rendered_alpha_sum(&mut surface)
            };
            assert_eq!(
                render_alpha(&mut app),
                0,
                "{kind:?} paints nothing at fade start"
            );
            app.tick(1_000 + (duration / 2.0) as u64);
            let mid = render_alpha(&mut app);
            assert!(mid > 0, "{kind:?} paints during fade-in");
            app.tick(1_000 + duration as u64);
            let full = render_alpha(&mut app);
            assert!(full > mid, "{kind:?} reaches full opacity");

            app.close_menu(1_000 + duration as u64);
            assert_eq!(app.menus.open, None);
            app.tick(1_000 + duration as u64 + (duration / 2.0) as u64);
            let closing = render_alpha(&mut app);
            assert!(
                closing > 0 && closing < full,
                "{kind:?} fades out while visible"
            );
            app.tick(1_000 + (2.0 * duration) as u64);
            assert_eq!(app.menus.active_kind(), None);
            assert_eq!(
                render_alpha(&mut app),
                0,
                "{kind:?} settles to blank after close fade"
            );
        }
    }

    fn assert_pill_frame_opaque(app: &mut DockApp, label: &str) -> (u32, u32) {
        let spec = app.layer_specs()[0].clone();
        let (width, height) = spec.wire_size();
        let mut surface = app.render_window("pill", width, height, 1.0).unwrap();
        assert_eq!(
            (surface.width() as u32, surface.height() as u32),
            (width, height),
            "{label}: frame size must match the layer spec"
        );
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let mut painted = 0u64;
        let mut max_alpha = 0u8;
        for y in 0..height as usize {
            for x in 0..width as usize {
                let alpha = data[y * stride + x * 4 + 3];
                max_alpha = max_alpha.max(alpha);
                if alpha > 0 {
                    painted += 1;
                }
            }
        }
        let band = app.router.band_len.max(app.typed_config.layout.icon_size);
        assert!(max_alpha >= 200, "{label}: blank dock frame");
        assert!(
            painted as f64 >= band * 2.0,
            "{label}: painted={painted} max_alpha={max_alpha} band={band}"
        );
        (width, height)
    }

    #[test]
    fn panel_open_and_close_frames_stay_opaque_with_keyboard_toggled_in_place() {
        let mut app = volume_app("panel-frames");
        set_volume(&mut app, 72.0, false, SpeakerKind::Speaker, 1_000.0);
        app.tick(1_000);
        let resting_spec = app.layer_specs()[0].clone();
        assert_eq!(
            resting_spec.keyboard,
            tinshell_window::KeyboardInteractivity::None
        );

        pointer_enter(&mut app, "volume", 1_000);
        assert_eq!(app.panel_hub.current(), Some("volume"));
        assert_eq!(
            app.layer_specs()[0].keyboard,
            tinshell_window::KeyboardInteractivity::OnDemand
        );
        let mut seen_on_demand = false;
        let mut seen_none_back = false;
        let mut t = 1_000u64;
        for _ in 0..25 {
            t += 16;
            app.tick(t);
            assert_pill_frame_opaque(&mut app, "opening");
            let spec = app.layer_specs()[0].clone();
            assert_eq!(spec.wire_size(), resting_spec.wire_size());
            assert_eq!(spec.margins, resting_spec.margins);
            assert_eq!(
                spec.keyboard,
                tinshell_window::KeyboardInteractivity::OnDemand
            );
            seen_on_demand = true;
        }
        assert!(!app.live.panel.is_animating());

        let leave_ms = t + 100;
        pointer_leave(&mut app, leave_ms);
        for _ in 0..90 {
            t += 16;
            app.tick(t);
            assert_pill_frame_opaque(&mut app, "closing");
            let spec = app.layer_specs()[0].clone();
            if app.panel_hub.is_open() {
                assert_eq!(
                    spec.keyboard,
                    tinshell_window::KeyboardInteractivity::OnDemand
                );
                seen_on_demand = true;
            } else {
                assert_eq!(spec.keyboard, tinshell_window::KeyboardInteractivity::None);
                seen_none_back = true;
            }
            if seen_none_back {
                break;
            }
        }
        assert!(seen_on_demand && seen_none_back);
        assert!(app.panel_hub.current().is_none());
        assert_eq!(app.layer_specs()[0].wire_size(), resting_spec.wire_size());
        assert_eq!(app.layer_specs()[0].margins, resting_spec.margins);
    }

    #[test]
    fn hide_to_show_from_open_overflow_panel_rehomes_without_overlap_or_clip() {
        let mut app = app("hide-show-reveal");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Hide);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        let icon = app.typed_config.layout.icon_size;

        app.open_panel_from_route(
            "overflow",
            crate::input::PanelOrigin::Pointer,
            1_000.0,
            true,
        );
        assert!(app.row.is_revealed());
        let mut t = 1_000u64;
        for _ in 0..40 {
            t += 16;
            app.tick(t);
            if !app.row.is_revealing() {
                break;
            }
        }
        assert!(app.row.is_revealed());
        assert!(!app.row.is_revealing());

        // Live menu selection: Hide -> Show while the reveal session is open.
        app.run_step_action("overflow", 1, t);
        assert!(!app.row.is_revealed());
        assert!(!app.row.has_collapse_deadline());

        let check_frame = |app: &mut DockApp, label: &str| {
            let spec = app.layer_specs()[0].clone();
            let (width, height) = spec.wire_size();
            let surface = app.render_window("pill", width, height, 1.0).unwrap();
            assert_eq!(
                (surface.width() as u32, surface.height() as u32),
                (width, height),
                "{label}: layer size mismatch"
            );
            assert_eq!(
                width as f64,
                app.router.band_len.max(icon).round(),
                "{label}: layer width differs from band"
            );
            let mut boxes: Vec<(String, f64)> = app
                .row
                .entries()
                .iter()
                .filter(|entry| !entry.hidden && entry.appear > 0.001)
                .map(|entry| (entry.name.clone(), entry.slot - app.router.band_start))
                .collect();
            boxes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            for (name, x) in &boxes {
                assert!(*x >= -0.5, "{label}: {name} clips left at {x}");
                assert!(
                    *x + icon <= f64::from(width) + 0.5,
                    "{label}: {name} clips right at {x} of {width}"
                );
            }
            for pair in boxes.windows(2) {
                assert!(
                    pair[1].1 >= pair[0].1 + icon - 0.5,
                    "{label}: {} at {} overlaps {} at {}",
                    pair[0].0,
                    pair[0].1,
                    pair[1].0,
                    pair[1].1
                );
            }
        };
        check_frame(&mut app, "hide-show-start");
        let mut frames = 0;
        loop {
            frames += 1;
            assert!(frames < 400, "hide->show transition did not settle");
            let deadline = app.next_deadline_ms().unwrap_or(t + 16);
            t = deadline.max(t + 16);
            app.tick(t);
            check_frame(&mut app, &format!("hide-show t={t}"));
            if !app.row.is_animating()
                && !app.row.is_revealing()
                && !app.row.has_collapse_deadline()
            {
                break;
            }
        }
        // Wait past the old overflowIdle window: no stale reveal may remain.
        t += app.typed_config.timing.overflow_idle.ceil() as u64 + 1;
        app.tick(t);
        check_frame(&mut app, "hide-show-after-idle");
        let offsets = app
            .row
            .compute_offsets_for(app.row.geometry(), app.row.is_revealed());
        let hidden = app.row.hidden_names();
        for entry in app.row.entries() {
            assert!(
                (entry.slot - offsets[&entry.name]).abs() < 0.5,
                "after settle {} at {} expected {}",
                entry.name,
                entry.slot,
                offsets[&entry.name]
            );
            if entry.name != "overflow" && hidden.contains(&entry.name) {
                assert!(entry.hidden, "{} parks in Show", entry.name);
            } else {
                assert!(!entry.hidden, "{} stays visible in Show", entry.name);
                assert_eq!(entry.appear, 1.0);
            }
        }
    }

    fn assert_overflow_frame_bounds(app: &mut DockApp, label: &str) {
        let spec = app.layer_specs()[0].clone();
        let (width, height) = spec.wire_size();
        let icon = app.typed_config.layout.icon_size;
        let geometry = app.row.geometry().clone();
        let (row_len, grow_len) = match geometry.grow_axis {
            crate::layout::Axis::Y => (f64::from(width), f64::from(height)),
            crate::layout::Axis::X => (f64::from(height), f64::from(width)),
        };
        let expected_row_len = app.router.band_len.max(icon).round();
        assert_eq!(
            row_len, expected_row_len,
            "{label}: layer row extent differs from band {}",
            geometry.position
        );
        let mut surface = app.render_window("pill", width, height, 1.0).unwrap();
        assert_eq!(
            (surface.width() as u32, surface.height() as u32),
            (width, height),
            "{label}: buffer differs from layer size"
        );
        let entries: Vec<_> = app
            .row
            .entries()
            .iter()
            .filter(|entry| !entry.hidden && entry.appear > 0.001)
            .cloned()
            .collect();
        for entry in &entries {
            let row_coord = entry.slot - app.router.band_start;
            assert!(
                row_coord >= -0.5 && row_coord + icon <= row_len + 0.5,
                "{label}: {} at {row_coord} box {icon} outside row extent {row_len} (bandStart={} slot={} appear={} panelOpen={} panelOh={})",
                entry.name,
                app.router.band_start,
                entry.slot,
                entry.appear,
                entry.panel_open,
                entry.panel_oh
            );
            assert!(
                entry.panel_oh <= grow_len + 0.5,
                "{label}: {} panel {:.1} exceeds grow extent {grow_len}",
                entry.name,
                entry.panel_oh
            );
        }
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        for entry in &entries {
            let row0 = (entry.slot - app.router.band_start).round().max(0.0) as usize;
            let grow_px = if entry.panel_open {
                entry.panel_oh.round() as usize
            } else {
                icon.round() as usize
            };
            let grow0 = if geometry.grow_dir < 0 {
                grow_len.round() as usize - grow_px.min(grow_len.round() as usize)
            } else {
                0
            };
            let (x0, y0, bw, bh) = match geometry.grow_axis {
                crate::layout::Axis::Y => (row0, grow0, icon.round() as usize, grow_px),
                crate::layout::Axis::X => (grow0, row0, grow_px, icon.round() as usize),
            };
            let mut painted = 0u32;
            for y in y0..(y0 + bh).min(height as usize) {
                for x in x0..(x0 + bw).min(width as usize) {
                    if data[y * stride + x * 4 + 3] > 0 {
                        painted += 1;
                    }
                }
            }
            assert!(
                painted > 0,
                "{label}: {} has no painted pixels in box x={x0} y={y0} w={bw} h={bh} surface={width}x{height} appear={}",
                entry.name,
                entry.appear
            );
        }
    }

    #[test]
    fn overflow_transition_frames_fit_layer_extent() {
        for position in crate::layout::POSITIONS {
            let mut app = app("overflow-bounds");
            app.backend = tinshell_applets::Backend::empty();
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Auto);
            app.commit_position(position);
            app.sync_model_visibility();
            app.register_window(WindowId(1), DockWindowRole::Pill);
            app.router.note_geometry_commit(-1000.0);
            app.tick(1_000);
            assert_overflow_frame_bounds(&mut app, &format!("{position} resting"));
            let (ox, oy) = applet_point(&app, "overflow");
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                ox,
                oy,
                1_000,
            );
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                ox,
                oy,
                1_010,
            );
            let mut t = 1_000u64;
            assert_overflow_frame_bounds(&mut app, &format!("{position} reveal-start"));
            while app.row.is_revealing() || app.live.panel.is_animating() {
                t = app.next_deadline_ms().expect("reveal deadline").max(t + 1);
                app.tick(t);
                assert_overflow_frame_bounds(&mut app, &format!("{position} revealing t={t}"));
                assert!(t < 4_000);
            }
            app.close_overflow_panel(t as f64);
            let names: Vec<String> = app.row.entries().iter().map(|e| e.name.clone()).collect();
            for name in names {
                app.row.cursor_leave(&name, t as f64);
            }
            while app.row.is_revealed() || app.row.is_animating() || app.live.panel.is_animating() {
                t = app
                    .next_deadline_ms()
                    .expect("collapse deadline")
                    .max(t + 1);
                app.tick(t);
                assert_overflow_frame_bounds(&mut app, &format!("{position} collapsing t={t}"));
                assert!(t < 10_000, "{position} stuck at t={t}");
            }
            assert_overflow_frame_bounds(&mut app, &format!("{position} collapsed"));
        }
    }

    #[test]
    fn status_visibility_changes_animate_through_overflow_under_layer_extent() {
        let mut app = app("status-anim");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("bottom-right");
        app.models.wifi.hidden = false;
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        assert_overflow_frame_bounds(&mut app, "status resting");
        let hidden_width = app.layer_specs()[0].wire_size().0;
        assert!(!app.row.entry("wifi").unwrap().hidden);
        app.models.wifi.hidden = true;
        app.sync_model_visibility();
        assert!(app.row.is_animating(), "status hide must animate");
        let mut t = 1_000u64;
        let mut saw_fade = false;
        let mut saw_glide = false;
        while app.row.is_animating() {
            t = app
                .next_deadline_ms()
                .expect("status hide frame")
                .max(t + 1);
            app.tick(t);
            assert_overflow_frame_bounds(&mut app, &format!("status hiding t={t}"));
            if let Some(wifi) = app.row.entry("wifi")
                && !wifi.hidden
                && wifi.suppressed
                && wifi.appear > 0.001
                && wifi.appear < 0.999
            {
                saw_fade = true;
            }
            if app.row.entry("wifi").is_none_or(|entry| entry.hidden)
                && app
                    .row
                    .entries()
                    .iter()
                    .any(|entry| entry.name != "overflow" && !entry.hidden && entry.appear > 0.999)
            {
                saw_glide = true;
            }
            assert!(t < 10_000, "status hide stuck at {t}");
        }
        assert!(
            saw_fade && saw_glide,
            "hide frames need fade and glide: {saw_fade} {saw_glide}"
        );
        assert_overflow_frame_bounds(&mut app, "status hidden");
        assert!(app.row.entry("wifi").unwrap().hidden);
        assert_eq!(
            app.layer_specs()[0].wire_size().0,
            hidden_width,
            "preallocated layer keeps its extent when applets hide"
        );

        app.tick(t + 1_000);
        app.models.wifi.hidden = false;
        app.sync_model_visibility();
        assert!(app.row.is_animating(), "status unhide must animate");
        let mut saw_glide = false;
        let mut saw_appear = false;
        t += 1_000;
        while app.row.is_animating() {
            t = app
                .next_deadline_ms()
                .expect("status unhide frame")
                .max(t + 1);
            app.tick(t);
            assert_overflow_frame_bounds(&mut app, &format!("status unhiding t={t}"));
            if let Some(wifi) = app.row.entry("wifi") {
                if wifi.suppressed && wifi.appear < 0.001 {
                    saw_glide = true;
                }
                if wifi.appear > 0.001 && wifi.appear < 0.999 {
                    saw_appear = true;
                }
            }
            assert!(t < 12_000, "status unhide stuck at {t}");
        }
        assert!(
            saw_glide && saw_appear,
            "unhide frames need glide and fade-in: {saw_glide} {saw_appear}"
        );
        let wifi = app.row.entry("wifi").unwrap();
        assert!(!wifi.hidden && !wifi.suppressed && wifi.appear >= 0.999);
        assert_overflow_frame_bounds(&mut app, "status visible");
    }

    #[test]
    fn overflow_mode_transition_frames_fit_layer_extent() {
        for position in ["bottom-right", "bottom-middle", "right-middle"] {
            for (from, to) in [
                (OverflowMode::Auto, OverflowMode::Show),
                (OverflowMode::Show, OverflowMode::Hide),
                (OverflowMode::Hide, OverflowMode::Auto),
            ] {
                let mut app = app("mode-bounds");
                app.backend = tinshell_applets::Backend::empty();
                app.set_screen_size(1440.0, 900.0);
                app.apply_overflow_mode(from);
                app.commit_position(position);
                app.sync_model_visibility();
                app.register_window(WindowId(1), DockWindowRole::Pill);
                app.router.note_geometry_commit(-1000.0);
                app.tick(1_000);
                let mut t = 1_000u64;
                while app.row.is_animating() {
                    t = app.next_deadline_ms().expect("startup frame").max(t + 1);
                    app.tick(t);
                }
                app.apply_overflow_mode_at(to, t);
                let label = format!("{position} {from:?}->{to:?}");
                assert_overflow_frame_bounds(&mut app, &format!("{label} start t={t}"));
                while app.row.is_animating() {
                    t = app.next_deadline_ms().expect("mode frame").max(t + 1);
                    app.tick(t);
                    assert_overflow_frame_bounds(&mut app, &format!("{label} t={t}"));
                    assert!(t < 12_000, "{label} stuck t={t}");
                }
                app.tick(t + 1);
                assert_overflow_frame_bounds(&mut app, &format!("{label} settled"));
            }
        }
    }

    #[test]
    fn overflow_reveal_and_collapse_frames_stay_painted_with_preallocated_band() {
        let mut app = app("overflow-frames");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("top-right");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        let resting_spec = app.layer_specs()[0].clone();
        let (x, y) = applet_point(&app, "overflow");
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            1_000,
        );
        assert!(app.row.is_revealing());
        assert_eq!(app.layer_specs()[0].wire_size(), resting_spec.wire_size());
        assert_eq!(app.layer_specs()[0].margins, resting_spec.margins);
        let mut t = 1_000u64;
        assert_pill_frame_opaque(&mut app, "reveal-start");
        for _ in 0..35 {
            t += 16;
            app.tick(t);
            assert_pill_frame_opaque(&mut app, "revealing");
        }
        assert!(!app.row.is_revealing());

        app.finalize_overflow_close(t as f64);
        t += app.typed_config.timing.overflow_idle.ceil() as u64 + 1;
        app.tick(t);
        assert_pill_frame_opaque(&mut app, "collapse-start");
        let mut settled = false;
        for _ in 0..90 {
            t += 16;
            app.tick(t);
            assert_pill_frame_opaque(&mut app, "collapsing");
            if !app.row.is_animating()
                && !app.row.is_revealing()
                && app.layer_specs()[0].wire_size() == resting_spec.wire_size()
            {
                settled = true;
                break;
            }
        }
        assert!(
            settled,
            "collapse must settle back to the resting band: spec={:?} resting={:?} anim={} rev={} revealed={} band={}",
            app.layer_specs()[0].wire_size(),
            resting_spec.wire_size(),
            app.row.is_animating(),
            app.row.is_revealing(),
            app.row.is_revealed(),
            app.router.band_len
        );
    }

    fn media_ring_pixels(app: &DockApp, key: &str, panel_open: bool, growth: f64) -> usize {
        let sample = app.samples.get(key).cloned().expect("live sample");
        let mut samples = BTreeMap::new();
        samples.insert(key.to_string(), sample);
        let geometry = app.row.geometry().clone();
        let scene = crate::render::DockScene::manual(
            &app.typed_config,
            &geometry,
            vec![crate::render::SceneEntry {
                name: key.to_string(),
                slot: 0.0,
                hidden: false,
                suppressed: false,
                appear: 1.0,
                panel_open,
                panel_oh: crate::live::growth_oh(&app.typed_config, growth),
            }],
            &app.clock,
            &samples,
        );
        let mut surface = crate::render::render_scene_surface(&scene, 2.0).unwrap();
        surface.flush();
        let width = surface.width() as usize;
        let height = surface.height() as usize;
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let mut pixels = 0usize;
        for y in 0..height {
            for x in 0..width {
                let i = y * stride + x * 4;
                let b = u32::from(data[i]);
                let g = u32::from(data[i + 1]);
                let r = u32::from(data[i + 2]);
                let a = u32::from(data[i + 3]);
                if a > 20 && r > 120 && r > g + 25 && b > g + 10 {
                    pixels += 1;
                }
            }
        }
        pixels
    }

    fn media_ring_app(name: &str, position: &str, display: usize) -> DockApp {
        let mut app = volume_app(name);
        app.set_screen_size(1440.0, 900.0);
        app.commit_position(position);
        app.router.note_geometry_commit(-1000.0);
        app.models.media.hidden = false;
        app.models.media.no_player = false;
        app.models.media.playing = true;
        app.models.media.player.clear();
        app.models.media.length_us = 200_000_000;
        app.models.media.position_us = 50_000_000;
        app.models.media.sampled_at_ms = 0.0;
        app.models.media.last_active_ms = Some(0.0);
        app.models.media.step.set_direct(display);
        app.row.set_applet_hidden("media", false);
        app.sync_model_visibility();
        app.tick(1_000);
        app.row.set_applet_hidden("media", false);
        app.models.media.step.set_direct(display);
        app.sync_model_visibility();
        app.tick(1_000);
        assert!(
            app.row.entry("media").is_some_and(|entry| !entry.hidden),
            "{name}: media applet must be visible"
        );
        app
    }

    #[test]
    fn applet_panel_ring_frames_retract_for_stationary_option1_and_moving_selection() {
        for position in ["top-right", "bottom-middle", "right-middle", "left-middle"] {
            for (display, moving) in [(0usize, false), (2usize, true)] {
                let name = format!("ring-frames-{position}-{display}");
                let mut app = media_ring_app(&name, position, display);
                pointer_enter(&mut app, "media", 1_000);
                assert_eq!(app.live.panel.name.as_deref(), Some("media"));
                let mut now = 1_000u64;
                let mut open_frames = 0usize;
                let mut first_ring = None;
                let mut mid_ring = None;
                let mut last_ring = 0usize;
                while app.live.panel.is_animating() {
                    now = app.next_deadline_ms().expect("open deadline");
                    app.tick(now);
                    open_frames += 1;
                    let growth = app.live.panel.growth;
                    let expected = ((now - 1_000) as f64 / 300.0).clamp(0.0, 1.0);
                    assert!(
                        (growth - expected).abs() < 1e-9,
                        "{name}: open frame growth {growth} expected {expected}"
                    );
                    let Some(crate::render::LiveVisual::Step(sample)) =
                        app.samples.get("media").and_then(|s| s.visual.as_ref())
                    else {
                        panic!("{name}: missing media step sample");
                    };
                    assert!(
                        (sample.ring_fill - (1.0 - growth)).abs() < 1e-9,
                        "{name}: ring fill {} at growth {growth}",
                        sample.ring_fill
                    );
                    if first_ring.is_none() {
                        first_ring = Some(media_ring_pixels(&app, "media", true, growth));
                    }
                    if mid_ring.is_none() && growth >= 0.5 {
                        mid_ring = Some(media_ring_pixels(&app, "media", true, growth));
                    }
                    if growth >= 1.0 {
                        last_ring = media_ring_pixels(&app, "media", true, growth);
                    }
                }
                let first_ring = first_ring.expect("open ring frame");
                let mid_ring = mid_ring.expect("mid-open ring frame");
                assert!(open_frames >= 15, "{name}: only {open_frames} open frames");
                assert!(
                    first_ring > mid_ring && mid_ring > 0,
                    "{name}: opening ring should retract: {first_ring}/{mid_ring}/{last_ring}"
                );
                assert_eq!(last_ring, 0, "{name}: settled ring must be fully retracted");
                if !moving {
                    assert_eq!(
                        app.models.media.step.display, 0.0,
                        "{name}: option 1 circle stays at the origin"
                    );
                }

                pointer_leave(&mut app, now + 1_000);
                app.tick(now + 1_220);
                assert!(
                    app.live.panel.closing,
                    "{name}: leave grace did not start close"
                );
                let close_start = now + 1_220;
                let mut stages = [0.875_f64, 0.525, 0.152];
                let mut stage = 0usize;
                let mut close_counts = Vec::new();
                while app.panel_hub.is_open() {
                    let close_now = app.next_deadline_ms().expect("close deadline");
                    app.tick(close_now);
                    let t = ((close_now - close_start) as f64 / 300.0).clamp(0.0, 1.0);
                    let expected = 1.0 - t * t * t;
                    let growth = app.live.panel.growth;
                    if app.panel_hub.is_open() {
                        assert!(
                            (growth - expected).abs() < 1e-9,
                            "{name}: close growth {growth} expected {expected}"
                        );
                        let Some(crate::render::LiveVisual::Step(sample)) =
                            app.samples.get("media").and_then(|s| s.visual.as_ref())
                        else {
                            panic!("{name}: missing close sample");
                        };
                        assert!((sample.ring_fill - (1.0 - growth)).abs() < 1e-9);
                    }
                    if stage < stages.len() && growth <= stages[stage] && app.panel_hub.is_open() {
                        close_counts.push(media_ring_pixels(&app, "media", true, growth));
                        stages[stage] = -1.0;
                        stage += 1;
                    }
                }
                assert_eq!(stage, 3, "{name}: close skipped expected frame stages");
                let closed_ring = media_ring_pixels(&app, "media", false, 0.0);
                assert!(
                    close_counts.windows(2).all(|pair| pair[0] < pair[1])
                        && *close_counts.last().unwrap() < closed_ring,
                    "{name}: closing ring should expand back: {close_counts:?}, closed {closed_ring}"
                );
            }
        }
    }

    #[test]
    fn continuous_panel_ring_frames_animate_when_target_equals_dock_origin() {
        for position in ["top-right", "bottom-middle", "right-middle", "left-middle"] {
            for value in [0.0_f64, 50.0] {
                let name = format!("origin-ring-{position}-{value}");
                let mut app = volume_app(&name);
                app.set_screen_size(1440.0, 900.0);
                app.commit_position(position);
                app.router.note_geometry_commit(-1000.0);
                set_volume(&mut app, value, false, SpeakerKind::Speaker, 1000.0);
                app.tick(1_000);
                pointer_enter(&mut app, "volume", 1_000);
                let mut now = 1_000u64;
                let mut mid_fill = None;
                while app.live.panel.is_animating() {
                    now = app.next_deadline_ms().expect("open deadline");
                    app.tick(now);
                    let growth = app.live.panel.growth;
                    let expected = ((now - 1_000) as f64 / 300.0).clamp(0.0, 1.0);
                    assert!((growth - expected).abs() < 1e-9);
                    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
                    let expected_fill = crate::live::ring_fill_for(
                        &app.typed_config,
                        app.row.geometry(),
                        crate::live::growth_oh(&app.typed_config, growth),
                        value,
                    );
                    assert!((sample.ring_fill - expected_fill).abs() < 1e-9);
                    if mid_fill.is_none() && growth >= 0.5 {
                        mid_fill = Some(sample.ring_fill);
                    }
                }
                let mid_fill = mid_fill.expect("mid-open ring fill");
                if value == 0.0 {
                    assert!(
                        (mid_fill - 0.5).abs() < 0.01,
                        "{name}: open ring at origin should track growth, got {mid_fill}"
                    );
                } else {
                    assert!(
                        mid_fill < 0.05,
                        "{name}: moving ring should already retract, got {mid_fill}"
                    );
                }
                let open_fill = app
                    .samples
                    .get("volume")
                    .unwrap()
                    .live
                    .clone()
                    .unwrap()
                    .ring_fill;
                assert!(open_fill < 0.002, "{name}: settled open fill {open_fill}");

                pointer_leave(&mut app, now + 1_000);
                app.tick(now + 1_220);
                let close_start = now + 1_220;
                let mut close_mid = None;
                while app.panel_hub.is_open() {
                    let close_now = app.next_deadline_ms().expect("close deadline");
                    app.tick(close_now);
                    let t = ((close_now - close_start) as f64 / 300.0).clamp(0.0, 1.0);
                    let expected = 1.0 - t * t * t;
                    let growth = app.live.panel.growth;
                    if app.panel_hub.is_open() {
                        assert!((growth - expected).abs() < 1e-9);
                    }
                    if close_mid.is_none() && app.panel_hub.is_open() && t >= 0.9 {
                        close_mid = Some(
                            app.samples
                                .get("volume")
                                .unwrap()
                                .live
                                .clone()
                                .unwrap()
                                .ring_fill,
                        );
                    }
                }
                let close_mid = close_mid.expect("mid-close ring fill");
                assert!(
                    close_mid > 0.0 && close_mid < 1.0,
                    "{name}: closing ring should expand back, got {close_mid}"
                );
                let closed_fill = app
                    .samples
                    .get("volume")
                    .unwrap()
                    .live
                    .clone()
                    .unwrap()
                    .ring_fill;
                assert!(
                    (closed_fill - 1.0).abs() < 1e-9,
                    "{name}: closed fill {closed_fill}"
                );
            }
        }
    }

    #[test]
    fn pointer_cursor_marks_dock_text_entries_and_password_field_as_text() {
        let mut app = app("text-cursor");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        app.menus.open = Some(MenuKind::ScreengrabSettings);
        app.sync_open_menu_panel();
        let storage_label = app.typed_config.appearance.icons.screengrab_storage.clone();
        let row = settings_row(&app, &storage_label);
        scroll_menu_to_row(&mut app, row);
        let model = app.live_menu_model().unwrap();
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_width = app.menu_row_width(model.rows.len(), panel);
        let row_rect = tinshell_draw::Rect::new(
            panel.x + crate::menu::MENU_PAD,
            panel.y + crate::menu::MENU_PAD + row as f64 * crate::menu::ROW_HEIGHT
                - app.menus.scroll,
            row_width,
            crate::menu::ROW_HEIGHT,
        );
        let (_surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).unwrap();
        let canvas = tinshell_draw::Canvas::new(&cr);
        let field = crate::menu::inline_entry_field_rect(
            &canvas,
            &app.typed_config,
            row_rect,
            &storage_label,
        );
        assert_eq!(
            app.pointer_cursor(
                "menu",
                field.x + field.width / 2.0,
                field.y + field.height / 2.0
            ),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            app.pointer_cursor("menu", row_rect.x + 2.0, row_rect.y + row_rect.height / 2.0),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            app.pointer_cursor(
                "pill",
                field.x + field.width / 2.0,
                field.y + field.height / 2.0
            ),
            tinshell_ui::CursorRole::Default
        );

        app.menus.open = Some(MenuKind::Wifi);
        app.models.wifi.menu_scan = false;
        app.models.wifi.scanning = false;
        app.models.wifi.scan_deadline_ms = None;
        app.models.refresh_wifi_menu(&mut app.backend);
        app.models.wifi.menu_scan = false;
        app.models.wifi.scanning = false;
        app.models.wifi.scan_deadline_ms = None;
        app.models.wifi.password_for = Some("Cafe0".to_string());
        app.menus.panel_rect = None;
        app.sync_open_menu_panel();
        let model = app.live_menu_model().unwrap();
        let index = model
            .rows
            .iter()
            .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
            .expect("password entry row");
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let row_width = app.menu_row_width(model.rows.len(), panel);
        let row_rect = tinshell_draw::Rect::new(
            panel.x + crate::menu::MENU_PAD,
            panel.y + crate::menu::MENU_PAD + index as f64 * crate::menu::ROW_HEIGHT
                - app.menus.scroll,
            row_width,
            crate::menu::ROW_HEIGHT,
        );
        let field = crate::menu::password_entry_field_rect(row_rect, &app.typed_config);
        assert_eq!(
            app.pointer_cursor(
                "menu",
                field.x + field.width / 2.0,
                field.y + field.height / 2.0
            ),
            tinshell_ui::CursorRole::Text
        );
        let eye = crate::menu::password_eye_rect(row_rect, &app.typed_config);
        assert_eq!(
            app.pointer_cursor("menu", eye.x + eye.width / 2.0, eye.y + eye.height / 2.0),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            app.pointer_cursor("menu", 2.0, 2.0),
            tinshell_ui::CursorRole::Default
        );
    }
}
