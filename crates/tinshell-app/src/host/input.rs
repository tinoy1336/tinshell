use super::*;

pub(super) fn emit_pointer(
    state: &mut LoopData,
    window: WindowId,
    kind: PointerKind,
    x: f64,
    y: f64,
    serial: Option<u32>,
) {
    let modifiers = state.host.borrow().modifiers;
    state
        .events
        .borrow_mut()
        .push(RuntimeEvent::Window(WindowEvent::Pointer {
            window,
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers,
            serial,
        }));
}

pub(super) fn emit_touch(
    state: &mut LoopData,
    window: WindowId,
    phase: TouchPhase,
    id: i32,
    x: f64,
    y: f64,
) {
    state
        .events
        .borrow_mut()
        .push(RuntimeEvent::Window(WindowEvent::Touch {
            window,
            phase,
            id,
            x,
            y,
        }));
}

impl Dispatch<wl_seat::WlSeat, ()> for LoopData {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: wayland_client::WEnum::Value(capabilities),
        } = event
        {
            let mut host = state.host.borrow_mut();
            if capabilities.contains(wl_seat::Capability::Pointer) {
                if host.pointer.is_none() {
                    let pointer = seat.get_pointer(qh, ());
                    host.cursor_shape_device = host
                        .cursor_shape_manager
                        .as_ref()
                        .map(|manager| manager.get_pointer(&pointer, qh, ()));
                    host.pointer = Some(pointer);
                }
            } else if let Some(pointer) = host.pointer.take()
                && pointer.version() >= 3
            {
                if let Some(device) = host.cursor_shape_device.take() {
                    device.destroy();
                }
                host.cursor_shape.reset();
                pointer.release();
            }
            if capabilities.contains(wl_seat::Capability::Keyboard) {
                if host.keyboard.is_none() {
                    host.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(keyboard) = host.keyboard.take()
                && keyboard.version() >= 3
            {
                keyboard.release();
                host.xkb_state = None;
            }
            if capabilities.contains(wl_seat::Capability::Touch) {
                if host.touch.is_none() {
                    host.touch = Some(seat.get_touch(qh, ()));
                }
            } else if let Some(touch) = host.touch.take()
                && touch.version() >= 3
            {
                touch.release();
                host.touches.clear();
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for LoopData {
    fn event(
        state: &mut Self,
        _pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
                ..
            } => pointer_enter(state, serial, &surface, surface_x, surface_y),
            wl_pointer::Event::Leave { surface, .. } => pointer_leave(state, &surface),
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => pointer_motion(state, surface_x, surface_y),
            wl_pointer::Event::Button {
                serial,
                button,
                state: button_state,
                ..
            } => pointer_button(state, serial, button, button_state),
            wl_pointer::Event::Axis {
                time, axis, value, ..
            } => pointer_axis(state, time, axis, value),
            wl_pointer::Event::AxisSource { axis_source } => {
                pointer_axis_source(state, axis_source)
            }
            wl_pointer::Event::AxisDiscrete { .. } => {
                state.host.borrow_mut().axis_discrete = true;
            }
            wl_pointer::Event::AxisStop { time, .. } => {
                let mut host = state.host.borrow_mut();
                host.axis_time_ms = Some(time);
                host.axis_stop_pending = true;
                host.axis_has_pending = true;
            }
            wl_pointer::Event::Frame => pointer_frame(state),
            _ => {}
        }
    }
}

fn pointer_enter(
    state: &mut LoopData,
    serial: u32,
    surface: &wl_surface::WlSurface,
    surface_x: f64,
    surface_y: f64,
) {
    let window = {
        let mut host = state.host.borrow_mut();
        let window = surface_window(&host, surface);
        host.pointer_focus = window;
        host.pointer_position = (surface_x, surface_y);
        host.cursor_shape.enter(serial);
        window
    };
    if let Some(window) = window {
        emit_pointer(
            state,
            window,
            PointerKind::Enter,
            surface_x,
            surface_y,
            Some(serial),
        );
    }
}

fn pointer_leave(state: &mut LoopData, surface: &wl_surface::WlSurface) {
    let (focused, position) = {
        let mut host = state.host.borrow_mut();
        let focused = surface_window(&host, surface).or_else(|| host.pointer_focus.take());
        host.pointer_focus = None;
        host.reset_axis_frame();
        (focused, host.pointer_position)
    };
    if let Some(window) = focused {
        emit_pointer(
            state,
            window,
            PointerKind::Leave,
            position.0,
            position.1,
            None,
        );
    }
}

fn pointer_motion(state: &mut LoopData, surface_x: f64, surface_y: f64) {
    let window = {
        let mut host = state.host.borrow_mut();
        host.pointer_position = (surface_x, surface_y);
        host.pointer_focus
    };
    if let Some(window) = window {
        emit_pointer(
            state,
            window,
            PointerKind::Motion,
            surface_x,
            surface_y,
            None,
        );
    }
}

fn pointer_button(
    state: &mut LoopData,
    serial: u32,
    button: u32,
    button_state: wayland_client::WEnum<wl_pointer::ButtonState>,
) {
    let focused = {
        let mut host = state.host.borrow_mut();
        match button_state {
            wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed) => {
                host.pointer_press_serial = Some(serial);
            }
            wayland_client::WEnum::Value(wl_pointer::ButtonState::Released) => {
                host.pointer_press_serial = None;
            }
            _ => {}
        }
        (host.pointer_focus, host.pointer_position)
    };
    if let Some(window) = focused.0 {
        let kind = match button_state {
            wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed) => {
                PointerKind::Press(button)
            }
            wayland_client::WEnum::Value(wl_pointer::ButtonState::Released) => {
                PointerKind::Release(button)
            }
            _ => return,
        };
        emit_pointer(state, window, kind, focused.1.0, focused.1.1, Some(serial));
    }
}

fn pointer_axis(
    state: &mut LoopData,
    time: u32,
    axis: wayland_client::WEnum<wl_pointer::Axis>,
    value: f64,
) {
    let mut host = state.host.borrow_mut();
    host.axis_time_ms = Some(time);
    match axis {
        wayland_client::WEnum::Value(wl_pointer::Axis::VerticalScroll) => {
            host.axis_pending_y += value;
            host.axis_has_pending = true;
        }
        wayland_client::WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
            host.axis_pending_x += value;
            host.axis_has_pending = true;
        }
        _ => {}
    }
}

fn pointer_axis_source(
    state: &mut LoopData,
    axis_source: wayland_client::WEnum<wl_pointer::AxisSource>,
) {
    let mut host = state.host.borrow_mut();
    host.axis_source = match axis_source {
        wayland_client::WEnum::Value(wl_pointer::AxisSource::Wheel) => AxisSource::Wheel,
        wayland_client::WEnum::Value(wl_pointer::AxisSource::Finger) => AxisSource::Finger,
        wayland_client::WEnum::Value(wl_pointer::AxisSource::Continuous) => AxisSource::Continuous,
        _ => AxisSource::Unknown,
    };
}

fn pointer_frame(state: &mut LoopData) {
    let now_ms = state.now_ms();
    let (focused, first, second) = {
        let mut host = state.host.borrow_mut();
        let focused = (host.pointer_focus, host.pointer_position);
        let (first, second) = host.take_axis_frame(now_ms);
        (focused, first, second)
    };
    let Some(window) = focused.0 else {
        return;
    };
    if let Some(kind) = first {
        emit_pointer(state, window, kind, focused.1.0, focused.1.1, None);
    }
    if let Some(kind) = second {
        emit_pointer(state, window, kind, focused.1.0, focused.1.1, None);
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for LoopData {
    fn event(
        state: &mut Self,
        _keyboard: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: wayland_client::WEnum::Value(format),
                fd,
                size,
            } => update_keymap(&mut state.host.borrow_mut(), format as u32, fd, size),
            wl_keyboard::Event::Enter { surface, .. } => {
                let window = {
                    let mut host = state.host.borrow_mut();
                    let window = surface_window(&host, &surface);
                    host.keyboard_focus = window;
                    host.key_repeat.focus_lost();
                    window
                };
                if let Some(window) = window {
                    state
                        .events
                        .borrow_mut()
                        .push(RuntimeEvent::Window(WindowEvent::Focus {
                            window,
                            focused: true,
                        }));
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                let window = {
                    let mut host = state.host.borrow_mut();
                    host.key_repeat.focus_lost();
                    host.keyboard_focus.take()
                };
                if let Some(window) = window {
                    state
                        .events
                        .borrow_mut()
                        .push(RuntimeEvent::Window(WindowEvent::Focus {
                            window,
                            focused: false,
                        }));
                }
            }
            wl_keyboard::Event::Key {
                key,
                state: key_state,
                ..
            } => {
                let pressed = match key_state {
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed) => true,
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Released) => false,
                    _ => return,
                };
                let now = Instant::now();
                let payload = {
                    let mut host = state.host.borrow_mut();
                    let window = host.keyboard_focus;
                    let modifiers = host.modifiers;
                    let (keysym, utf8) = match host.xkb_state.as_mut() {
                        Some(xkb_state) => xkb_key_event(xkb_state, key, pressed),
                        None => (None, None),
                    };
                    if pressed {
                        if let Some(window) = window {
                            host.key_repeat
                                .press(window, key, keysym, utf8.clone(), now);
                        } else {
                            host.key_repeat.focus_lost();
                        }
                    } else {
                        host.key_repeat.release(key);
                    }
                    (window, key, keysym, utf8, modifiers)
                };
                if let Some(window) = payload.0 {
                    state
                        .events
                        .borrow_mut()
                        .push(RuntimeEvent::Window(WindowEvent::Key {
                            window,
                            keycode: payload.1,
                            keysym: payload.2,
                            utf8: payload.3,
                            pressed,
                            modifiers: payload.4,
                        }));
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state
                    .host
                    .borrow_mut()
                    .key_repeat
                    .set_info(rate, delay, Instant::now());
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                ..
            } => {
                let mut host = state.host.borrow_mut();
                host.modifiers = match host.xkb_state.as_mut() {
                    Some(xkb_state) => {
                        xkb_state.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, 0);
                        keyboard_modifiers(xkb_state)
                    }
                    None => modifier_masks(mods_depressed, mods_latched, mods_locked),
                };
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for LoopData {
    fn event(
        state: &mut Self,
        _touch: &wl_touch::WlTouch,
        event: wl_touch::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_touch::Event::Down {
                surface, id, x, y, ..
            } => {
                let window = {
                    let mut host = state.host.borrow_mut();
                    let window = surface_window(&host, &surface);
                    if let Some(window) = window {
                        host.touches.insert(id, (window, x, y));
                    }
                    window
                };
                if let Some(window) = window {
                    emit_touch(state, window, TouchPhase::Down, id, x, y);
                }
            }
            wl_touch::Event::Motion { id, x, y, .. } => {
                let window = {
                    let mut host = state.host.borrow_mut();
                    if let Some(entry) = host.touches.get_mut(&id) {
                        entry.1 = x;
                        entry.2 = y;
                        Some(entry.0)
                    } else {
                        None
                    }
                };
                if let Some(window) = window {
                    emit_touch(state, window, TouchPhase::Motion, id, x, y);
                }
            }
            wl_touch::Event::Up { id, .. } => {
                let contact = state.host.borrow_mut().touches.remove(&id);
                if let Some((window, x, y)) = contact {
                    emit_touch(state, window, TouchPhase::Up, id, x, y);
                }
            }
            wl_touch::Event::Cancel => {
                let contacts: Vec<(i32, WindowId, f64, f64)> = {
                    let mut host = state.host.borrow_mut();
                    host.touches
                        .drain()
                        .map(|(id, (window, x, y))| (id, window, x, y))
                        .collect()
                };
                for (id, window, x, y) in contacts {
                    emit_touch(state, window, TouchPhase::Cancel, id, x, y);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, OutputId> for LoopData {
    fn event(
        state: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        data: &OutputId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let mut emit = false;
        let snapshot = {
            let mut host = state.host.borrow_mut();
            let id = *data;
            host.output_revision = host.output_revision.wrapping_add(1);
            {
                let info = host.output_info.entry(id).or_insert_with(|| OutputInfo {
                    id,
                    ..OutputInfo::default()
                });
                match event {
                    wl_output::Event::Geometry {
                        x,
                        y,
                        physical_width,
                        physical_height,
                        make,
                        model,
                        transform,
                        ..
                    } => {
                        info.x = x;
                        info.y = y;
                        info.physical_width = physical_width;
                        info.physical_height = physical_height;
                        info.make = Some(make);
                        info.model = Some(model);
                        info.transform = match transform {
                            wayland_client::WEnum::Value(transform) => output_transform(transform),
                            wayland_client::WEnum::Unknown(code) => {
                                OutputTransform::Unknown(code as i32)
                            }
                        };
                        if output.version() < 2 {
                            emit = true;
                        }
                    }
                    wl_output::Event::Mode {
                        width,
                        height,
                        refresh,
                        ..
                    } => {
                        info.mode_width = width.max(0) as u32;
                        info.mode_height = height.max(0) as u32;
                        info.refresh_mhz = refresh;
                        if output.version() < 2 {
                            emit = true;
                        }
                    }
                    wl_output::Event::Scale { factor } => {
                        info.scale = factor.max(1);
                        if output.version() < 2 {
                            emit = true;
                        }
                    }
                    wl_output::Event::Name { name } => info.name = Some(name),
                    wl_output::Event::Done => emit = true,
                    _ => {}
                }
            }
            if emit {
                let change = if host.pending_outputs.remove(&id) {
                    OutputChange::Added
                } else {
                    OutputChange::Updated
                };
                host.output_info
                    .get(&id)
                    .cloned()
                    .map(|output| (output, change))
            } else {
                None
            }
        };
        if let Some((output, change)) = snapshot {
            state
                .events
                .borrow_mut()
                .push(RuntimeEvent::Output(OutputEvent { output, change }));
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, OutputId> for LoopData {
    fn event(
        state: &mut Self,
        _output: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        data: &OutputId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let id = *data;
        let snapshot = {
            let mut host = state.host.borrow_mut();
            let Some(info) = host.output_info.get_mut(&id) else {
                return;
            };
            let mut emit = false;
            match event {
                zxdg_output_v1::Event::LogicalPosition { x, y } => {
                    let changed = info.x != x || info.y != y;
                    info.x = x;
                    info.y = y;
                    if changed && info.logical_width.is_some() {
                        emit = true;
                    }
                }
                zxdg_output_v1::Event::LogicalSize { width, height } => {
                    let logical_width = (width > 0).then_some(f64::from(width));
                    let logical_height = (height > 0).then_some(f64::from(height));
                    if info.logical_width != logical_width || info.logical_height != logical_height
                    {
                        info.logical_width = logical_width;
                        info.logical_height = logical_height;
                        emit = true;
                    }
                }
                zxdg_output_v1::Event::Done => emit = true,
                _ => {}
            }
            if !emit {
                None
            } else {
                host.output_revision = host.output_revision.wrapping_add(1);
                let change = if host.pending_outputs.remove(&id) {
                    OutputChange::Added
                } else {
                    OutputChange::Updated
                };
                host.output_info
                    .get(&id)
                    .cloned()
                    .map(|output| (output, change))
            }
        };
        if let Some((output, change)) = snapshot {
            state
                .events
                .borrow_mut()
                .push(RuntimeEvent::Output(OutputEvent { output, change }));
        }
    }
}
