//! Runtime event routing for the dock: input, focus, outputs and timers.

use std::time::{SystemTime, UNIX_EPOCH};
use tinshell_ui::PRIMARY_POINTER_BUTTON;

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

const MOVE_DOUBLE_PRESS_MS: f64 = 400.0;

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
                    &crate::menu::MenuSurface {
                        rows: &model.rows,
                        panel,
                        scroll: self.menus.scroll,
                        scale,
                        spinner_angle: model.spinner_angle,
                        scrollbar: &self.menus.scrollbar,
                        opacity,
                    },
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
            .with_poll(|app: &mut Self| {
                app.poll_applets_socket();
            })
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
        let interrupted =
            self.pending_overflow_transition.is_some() || self.row.is_overflow_transitioning();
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
        if interrupted
            && (self.pending_overflow_transition.is_some() || self.row.is_overflow_transitioning())
        {
            self.interrupt_overflow_transition(self.host_now_ms as f64);
        }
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
                    let expected = self.layer_specs()[0].wire_size();
                    if (*width, *height) == expected {
                        self.configured_pill_size = Some((*width, *height));
                        let events = self.flush_deferred_pill_layout(now);
                        self.apply_route_events(events, now);
                        self.maybe_start_startup_animation();
                    }
                }
                Vec::new()
            }
            WindowEvent::Close(window) => self.handle_window_close(*window, now),
            WindowEvent::Focus { window, focused } => {
                self.handle_window_focus(*window, *focused, now)
            }
            WindowEvent::Pointer {
                window,
                kind,
                source,
                x,
                y,
                ..
            } => self.handle_window_pointer(*window, kind, *source, *x, *y, now),
            WindowEvent::Touch {
                window,
                phase,
                id,
                x,
                y,
            } => self.handle_window_touch(*window, *phase, *id, *x, *y, now),
            WindowEvent::Key {
                window,
                keysym,
                utf8,
                pressed,
                modifiers,
                ..
            } => {
                self.handle_window_key(*window, *keysym, utf8.as_deref(), *pressed, *modifiers, now)
            }
            _ => Vec::new(),
        }
    }
    fn handle_window_close(&mut self, window: WindowId, now: f64) -> Vec<RouteEvent> {
        let role = self.windows.remove(&window);
        self.configured_windows.remove(&window);
        if self.focused_window == Some(window) {
            self.focused_window = None;
        }
        if role.is_none() {
            return Vec::new();
        }
        if self.menus.open.is_some() {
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
    fn handle_window_focus(
        &mut self,
        window: WindowId,
        focused: bool,
        now: f64,
    ) -> Vec<RouteEvent> {
        if focused {
            self.focused_window = Some(window);
        } else if self.focused_window == Some(window) {
            self.focused_window = None;
        }
        let role = self.window_role(window);
        if self.row.blocks_interaction() {
            return Vec::new();
        }
        let events = self
            .router
            .route_focus(focused && role == Some(DockWindowRole::Pill), now);
        self.apply_route_events(events, now)
    }
    fn handle_window_pointer(
        &mut self,
        window: WindowId,
        kind: &PointerKind,
        runtime_source: RuntimeInputSource,
        x: f64,
        y: f64,
        now: f64,
    ) -> Vec<RouteEvent> {
        let role = self.window_role(window);
        let blocked = self.row.blocks_interaction();
        if runtime_source == RuntimeInputSource::Pointer {
            if role == Some(DockWindowRole::Pill) {
                match kind {
                    PointerKind::Enter | PointerKind::Motion => {
                        if let Some((ox, oy)) = self.pill_layer_origin() {
                            self.cursor_screen = Some((x + ox, y + oy));
                        }
                    }
                    PointerKind::Press(_) | PointerKind::Release(_) if !blocked => {
                        if let Some((ox, oy)) = self.pill_layer_origin() {
                            self.cursor_screen = Some((x + ox, y + oy));
                        }
                    }
                    PointerKind::Leave => self.cursor_screen = None,
                    _ => {}
                }
            } else if matches!(kind, PointerKind::Enter | PointerKind::Motion) {
                self.cursor_screen = None;
            }
        }
        if blocked {
            return Vec::new();
        }
        let source = match runtime_source {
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
            self.handle_menu_pointer(kind, x, y, source, now);
            return Vec::new();
        }
        if role != Some(DockWindowRole::Pill) {
            return Vec::new();
        }
        if self.handle_move_pointer(kind, x, y, now) {
            return Vec::new();
        }
        if self.handle_panel_pointer(kind, x, y, source, now) {
            return Vec::new();
        }
        let events = match kind {
            PointerKind::Enter => {
                self.router
                    .route_enter(&self.row, &self.typed_config, x, y, source, now)
            }
            PointerKind::Motion => {
                self.router
                    .route_motion(&self.row, &self.typed_config, x, y, source, now)
            }
            PointerKind::Leave => self.router.route_leave(source, now),
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => self
                .router
                .route_press(&self.row, &self.typed_config, x, y, source, now),
            PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => self
                .router
                .route_release(&self.row, &self.typed_config, x, y, source, now),
            PointerKind::Press(_)
            | PointerKind::Release(_)
            | PointerKind::Axis { .. }
            | PointerKind::ScrollAxis { .. } => Vec::new(),
        };
        self.apply_route_events(events, now)
    }
    fn handle_window_touch(
        &mut self,
        window: WindowId,
        phase: TouchPhase,
        id: i32,
        x: f64,
        y: f64,
        now: f64,
    ) -> Vec<RouteEvent> {
        if self.row.blocks_interaction() {
            return Vec::new();
        }
        let role = self.window_role(window);
        if role == Some(DockWindowRole::Pill) {
            match phase {
                TouchPhase::Down => self.set_touch_hold(id, true, now),
                TouchPhase::Up | TouchPhase::Cancel => self.set_touch_hold(id, false, now),
                TouchPhase::Motion => {}
            }
        }
        if role == Some(DockWindowRole::Corner) {
            if phase == TouchPhase::Down {
                self.corner_cancel(now);
            }
            return Vec::new();
        }
        if role == Some(DockWindowRole::Menu) {
            if phase == TouchPhase::Down {
                self.handle_menu_pointer(
                    &PointerKind::Press(PRIMARY_POINTER_BUTTON),
                    x,
                    y,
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
        if self.handle_move_touch(&phase, x, y, now) {
            return Vec::new();
        }
        if self.handle_panel_touch(&phase, x, y, now) {
            return Vec::new();
        }
        let events = match phase {
            TouchPhase::Down => self.router.route_press(
                &self.row,
                &self.typed_config,
                x,
                y,
                InputSource::Touch,
                now,
            ),
            TouchPhase::Motion => self.router.route_motion(
                &self.row,
                &self.typed_config,
                x,
                y,
                InputSource::Touch,
                now,
            ),
            TouchPhase::Up => self.router.route_release(
                &self.row,
                &self.typed_config,
                x,
                y,
                InputSource::Touch,
                now,
            ),
            TouchPhase::Cancel => self.router.route_leave(InputSource::Touch, now),
        };
        self.apply_route_events(events, now)
    }
    fn handle_window_key(
        &mut self,
        window: WindowId,
        keysym: Option<u32>,
        utf8: Option<&str>,
        pressed: bool,
        modifiers: tinshell_app::KeyModifiers,
        now: f64,
    ) -> Vec<RouteEvent> {
        if self.row.blocks_interaction() {
            return Vec::new();
        }
        if pressed && let Some(keysym) = keysym {
            if self.menu_key_with(keysym, modifiers, utf8) {
                return Vec::new();
            }
            if keysym == 0xff1b && self.window_role(window).is_some() {
                self.close_keyboard_dismiss(now);
            }
        }
        Vec::new()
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

mod menu;
mod pointer;
mod route;
mod step;
mod tick;

#[cfg(test)]
mod tests;
