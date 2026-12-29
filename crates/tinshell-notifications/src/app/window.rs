//! Window bindings, events and config hooks for the notifications app.
use super::*;
use tinshell_app::localtime::now_ms;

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

fn centre_event_cancels_flick(event: &WindowEvent) -> bool {
    matches!(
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
    )
}

impl NotificationsApp {
    fn handle_centre_window_event(&mut self, event: &WindowEvent) {
        if centre_event_cancels_flick(event) {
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
            } => self.handle_centre_key_event(*keysym, utf8.as_deref(), *modifiers),
            WindowEvent::Key { .. } => {}
            WindowEvent::Pointer { kind, x, y, .. } => {
                self.handle_centre_pointer_event(kind, *x, *y)
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                self.handle_centre_touch_event(*phase, *x, *y)
            }
            _ => {}
        }
    }

    fn handle_centre_key_event(
        &mut self,
        keysym: Option<u32>,
        utf8: Option<&str>,
        modifiers: KeyModifiers,
    ) {
        let Some(key) = map_window_key(keysym, utf8) else {
            return;
        };
        let mods = map_window_modifiers(modifiers);
        let _ = self.handle_centre_key(key, mods);
    }

    fn handle_centre_pointer_event(&mut self, kind: &PointerKind, x: f64, y: f64) {
        match kind {
            PointerKind::Enter | PointerKind::Motion => self.centre.hover_at(x, y),
            PointerKind::Leave => self.centre.hovered_hit = None,
            PointerKind::Press(button) if *button == 0x110 => {
                let action = self.centre.click(x, y);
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
                let source = tinshell_ui::scroll::ScrollSource::from(*source);
                self.centre_flick
                    .input(*dx, *dy, source, *stop, *timestamp_ms);
                if *dy != 0.0 {
                    let _ = self.centre.scroll_frame_by(*dy);
                }
            }
            PointerKind::Release(_) | PointerKind::Press(_) | PointerKind::Axis { .. } => {}
        }
    }

    fn handle_centre_touch_event(&mut self, phase: tinshell_app::TouchPhase, x: f64, y: f64) {
        match phase {
            tinshell_app::TouchPhase::Down => {
                self.centre_touch = Some(CentreTouch {
                    start_y: y,
                    last_y: y,
                    dragging: false,
                });
            }
            tinshell_app::TouchPhase::Motion => {
                let Some(touch) = self.centre_touch.as_mut() else {
                    return;
                };
                let dy = touch.last_y - y;
                touch.last_y = y;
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
                    let action = self.centre.click(x, y);
                    self.apply_centre_action(action);
                }
            }
            tinshell_app::TouchPhase::Cancel => {
                self.centre_touch = None;
            }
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
