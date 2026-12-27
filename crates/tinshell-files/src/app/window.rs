use super::*;

impl WindowApplication for FilesApp {
    fn window_bindings_revision(&self) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        let mut count = 0u64;
        for window in self.registry.windows() {
            if window.destroyed {
                continue;
            }
            count += 1;
            window.key.hash(&mut hasher);
            window.title.hash(&mut hasher);
            let spec = window.frame.spec();
            spec.default_width.to_bits().hash(&mut hasher);
            spec.default_height.to_bits().hash(&mut hasher);
            spec.min_width.to_bits().hash(&mut hasher);
            spec.min_height.to_bits().hash(&mut hasher);
        }
        count.hash(&mut hasher);
        Some(hasher.finish())
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        let identity = self.env.identity.window_identity();
        self.registry
            .windows()
            .iter()
            .filter(|window| !window.destroyed)
            .map(|window| {
                let spec = WindowSpec::xdg(
                    identity.app_id(WindowAppId::Files),
                    window.title.clone(),
                    window.frame.spec().size_rules(),
                );
                WindowBinding::new(window.key.clone(), spec)
            })
            .collect()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let Some(id) = self.window_id_for_key(key) else {
            return;
        };
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if let Some(window) = self.registry.get_mut(id) {
                    if *width > 0 {
                        window.width = f64::from(*width);
                    }
                    if *height > 0 {
                        window.height = f64::from(*height);
                    }
                    window.rerender();
                }
            }
            WindowEvent::Close(_) => {
                self.close_window(id);
            }
            WindowEvent::Focus { focused: true, .. } => {
                self.registry.focus(id);
                if let Some(window) = self.registry.get_mut(id) {
                    window.focused = true;
                }
            }
            WindowEvent::Focus { focused: false, .. } => {
                self.cancel_swipe_for_window(id);
                if self.drag.as_ref().is_some_and(|drag| drag.window_id == id) {
                    self.drag = None;
                }
                if let Some(window) = self.registry.get_mut(id) {
                    window.focused = false;
                    window.blur_text_inputs();
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                self.handle_key_press_event(id, *keysym, utf8.as_deref(), modifiers);
            }
            WindowEvent::Pointer {
                kind,
                x,
                y,
                modifiers,
                serial,
                ..
            } => {
                self.handle_pointer_with_modifiers(id, *kind, *x, *y, *modifiers, *serial);
            }
            WindowEvent::DndEnter { .. }
            | WindowEvent::DndMotion { .. }
            | WindowEvent::DndLeave { .. }
            | WindowEvent::DndDrop { .. }
            | WindowEvent::DragSourceFinished { .. } => {
                self.handle_dnd_event(id, event);
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                self.handle_touch(id, *phase, *x, *y);
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: false,
                ..
            } => {
                let key = utf8
                    .as_deref()
                    .and_then(|text| text.chars().next())
                    .filter(|ch| !ch.is_control())
                    .map(Key::Character)
                    .or_else(|| keysym.and_then(Key::from_keysym));
                if let Some(key) = key {
                    let _ = self.handle_key_release(id, key);
                }
            }
        }
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        let request = self.pending_drag_start.take()?;
        if let Some(drag) = self.drag.as_mut() {
            drag.wayland_requested = true;
            if let Some(window) = self.registry.get_mut(drag.window_id) {
                window.drag_ghost = None;
            }
        }
        Some(request)
    }

    fn drag_start_failed(&mut self) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if !drag.started {
            return;
        }
        drag.wayland_requested = false;
        let ghost = DragGhostVisual {
            x: drag.last_x,
            y: drag.last_y,
            emoji: drag.emoji,
            count: drag.count,
        };
        if let Some(window) = self.registry.get_mut(drag.window_id) {
            window.drag_ghost = Some(ghost);
        }
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        if self.scrollbar_drag.is_some() {
            return CursorRole::Grabbing;
        }
        if self.divider_dragging || self.column_drag.is_some() {
            return CursorRole::EwResize;
        }
        let Some(id) = self.window_id_for_key(key) else {
            return CursorRole::Default;
        };
        let Some(window) = self.registry.get(id) else {
            return CursorRole::Default;
        };
        let layout = crate::render::compute_layout(window);
        layout.hit_map(window).cursor_at(Point::new(x, y))
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let Some(id) = self.window_id_for_key(key) else {
            return Err(format!("files window '{key}' is not open"));
        };
        let Some(window) = self.registry.get(id) else {
            return Err(format!("files window '{key}' is not open"));
        };
        let square_corners = self.session.is_sole_tiled(&window.key);
        crate::render::render_browser_surface_with_corners(window, scale, square_corners)
            .map_err(|error| error.to_string())
    }

    fn output_event(&mut self, event: &OutputEvent) {
        if event.change == tinshell_app::event::OutputChange::Removed {
            self.outputs.retain(|output| output.id != event.output.id);
        } else if let Some(existing) = self
            .outputs
            .iter_mut()
            .find(|output| output.id == event.output.id)
        {
            *existing = event.output.clone();
        } else {
            self.outputs.push(event.output.clone());
        }
        self.session
            .set_context(tinshell_app::session::PlacementContext::from_outputs(
                &self.outputs,
            ));
    }
}

impl FilesApp {
    fn handle_key_press_event(
        &mut self,
        id: u64,
        keysym: Option<u32>,
        utf8: Option<&str>,
        modifiers: &KeyModifiers,
    ) {
        self.cancel_swipe_for_window(id);
        if let Some(window) = self.registry.get_mut(id) {
            window.cancel_flicks();
        }
        if !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && let Some(text) = utf8
            && text.chars().count() > 1
            && text.chars().all(|ch| !ch.is_control())
            && let Some(window) = self.registry.get_mut(id)
        {
            if let Some(rename) = window.status_rename.as_mut() {
                rename.input.insert_text(text);
                return;
            }
            if window.path_bar.is_editing() {
                for ch in text.chars() {
                    window.path_bar.input_mut().insert_char(ch);
                }
                return;
            }
        }
        let key = utf8
            .and_then(|text| text.chars().next())
            .filter(|ch| !ch.is_control())
            .map(Key::Character)
            .or_else(|| keysym.and_then(Key::from_keysym));
        let Some(key) = key else {
            return;
        };
        let mods = Modifiers {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            super_key: modifiers.super_key,
        };
        let _ = self.handle_key(id, key, mods);
    }

    fn handle_dnd_event(&mut self, id: u64, event: &WindowEvent) {
        match event {
            WindowEvent::DndEnter {
                x,
                y,
                accepts_uri_list,
                ..
            } => {
                let now = self.now;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drop_accepts_uri_list = *accepts_uri_list;
                    if !*accepts_uri_list {
                        window.clear_drop_hover();
                    }
                }
                if *accepts_uri_list {
                    let target = self.drop_hover_target_at(id, *x, *y);
                    if let Some(window) = self.registry.get_mut(id) {
                        window.set_drop_hover(target, now);
                    }
                }
            }
            WindowEvent::DndMotion { x, y, .. } => {
                let accepts = self
                    .registry
                    .get(id)
                    .is_some_and(|window| window.drop_accepts_uri_list);
                if accepts {
                    self.update_drop_hover(id, *x, *y);
                }
            }
            WindowEvent::DndLeave { .. } => {
                self.drag = None;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::DndDrop {
                x,
                y,
                paths,
                action,
                ..
            } => {
                let drop_action = if *action == DragAction::Copy {
                    DropAction::Copy
                } else {
                    DropAction::Move
                };
                if let Some(dest_dir) = self.drop_target_at(id, *x, *y) {
                    let result = if let Some(window) = self.registry.get_mut(id) {
                        window.drop_paths(paths, &dest_dir, drop_action, &self.hub)
                    } else {
                        Ok(())
                    };
                    if let Err(error) = result
                        && let Some(window) = self.registry.get_mut(id)
                    {
                        window.set_error(Some(error));
                    }
                }
                self.drag = None;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::DragSourceFinished { .. } => {
                self.drag = None;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            _ => {}
        }
    }
}
