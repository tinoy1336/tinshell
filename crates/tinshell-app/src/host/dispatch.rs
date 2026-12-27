use super::*;

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for LoopData {
    fn event(
        _state: &mut Self,
        _manager: &wl_data_device_manager::WlDataDeviceManager,
        _event: wl_data_device_manager::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_source::WlDataSource, DragSourceData> for LoopData {
    fn event(
        state: &mut Self,
        _source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        data: &DragSourceData,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Target { .. } => {}
            wl_data_source::Event::Send { mime_type, fd } => {
                let payload = data.payload_for(&mime_type);
                let mut file = fs::File::from(fd);
                let _ = std::thread::Builder::new()
                    .name("tinshell-app-dnd-send".to_string())
                    .spawn(move || {
                        let _ = file.write_all(&payload);
                        let _ = file.flush();
                    });
            }
            wl_data_source::Event::Cancelled => {
                let mut host = state.host.borrow_mut();
                if let Some(active) = host.active_drag_source.take() {
                    active.source.destroy();
                    if let Some(icon) = active.icon {
                        cleanup_drag_icon(icon);
                    }
                }
                drop(host);
                state.events.borrow_mut().push(RuntimeEvent::Window(
                    WindowEvent::DragSourceFinished {
                        window: data.window,
                        action: DragAction::None,
                        dropped: false,
                    },
                ));
            }
            wl_data_source::Event::DndDropPerformed => {
                if let Some(active) = state.host.borrow_mut().active_drag_source.as_mut() {
                    active.dropped = true;
                }
            }
            wl_data_source::Event::Action { dnd_action } => {
                let action = drag_action_from_wl(dnd_action);
                if let Some(active) = state.host.borrow_mut().active_drag_source.as_mut() {
                    active.action = action;
                }
            }
            wl_data_source::Event::DndFinished => {
                let action = {
                    let mut host = state.host.borrow_mut();
                    host.active_drag_source
                        .take()
                        .map(|active| {
                            active.source.destroy();
                            if let Some(icon) = active.icon {
                                cleanup_drag_icon(icon);
                            }
                            active.action
                        })
                        .unwrap_or(DragAction::None)
                };
                state.events.borrow_mut().push(RuntimeEvent::Window(
                    WindowEvent::DragSourceFinished {
                        window: data.window,
                        action,
                        dropped: true,
                    },
                ));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for LoopData {
    fn event(
        state: &mut Self,
        offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let mut host = state.host.borrow_mut();
        match event {
            wl_data_offer::Event::Offer { mime_type } => {
                if let Some(current) = host.active_offer_mut(offer)
                    && !current.mimes.iter().any(|known| known == &mime_type)
                {
                    current.mimes.push(mime_type);
                }
            }
            wl_data_offer::Event::Action { dnd_action } => {
                if let Some(current) = host.active_offer_mut(offer) {
                    current.action = drag_action_from_wl(dnd_action);
                    current.action_received = true;
                }
            }
            wl_data_offer::Event::SourceActions { source_actions } => {
                if let Some(current) = host.active_offer_mut(offer) {
                    current.source_actions = match source_actions {
                        wayland_client::WEnum::Value(actions) => actions,
                        wayland_client::WEnum::Unknown(_) => {
                            wl_data_device_manager::DndAction::empty()
                        }
                    };
                    current.source_actions_received = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for LoopData {
    fn event(
        state: &mut Self,
        _device: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                let mut host = state.host.borrow_mut();
                if let Some(old) = host.pending_offer.take() {
                    old.offer.destroy();
                }
                host.pending_offer = Some(DndOfferState::new(id));
            }
            wl_data_device::Event::Enter {
                serial,
                surface,
                x,
                y,
                id,
            } => {
                let (window, accepts, offer, source_actions) = {
                    let mut host = state.host.borrow_mut();
                    let mut chosen = None;
                    if let Some(id) = id {
                        let pending_matches = host
                            .pending_offer
                            .as_ref()
                            .is_some_and(|pending| pending.offer.id() == id.id());
                        let active_matches = host
                            .dnd_offer
                            .as_ref()
                            .is_some_and(|current| current.offer.id() == id.id());
                        if pending_matches {
                            chosen = host.pending_offer.take();
                        } else if !active_matches {
                            chosen = Some(DndOfferState::new(id));
                        }
                    } else if host.dnd_offer.is_none() {
                        chosen = host.pending_offer.take();
                    }
                    if let Some(chosen) = chosen {
                        if let Some(old) = host.dnd_offer.take() {
                            old.offer.destroy();
                        }
                        host.dnd_offer = Some(chosen);
                    }
                    if let Some(stale) = host.pending_offer.take() {
                        stale.offer.destroy();
                    }
                    let window = surface_window(&host, &surface);
                    let mut accepts = false;
                    let mut source_actions = wl_data_device_manager::DndAction::empty();
                    if let Some(current) = host.dnd_offer.as_mut() {
                        current.window = window;
                        current.x = x;
                        current.y = y;
                        current.serial = serial;
                        accepts = current.mimes.iter().any(|mime| mime == URI_LIST_MIME);
                        current.accepted = accepts;
                        if current.source_actions_received {
                            source_actions = current.source_actions;
                        }
                    }
                    let offer = host.dnd_offer.as_ref().map(|current| current.offer.clone());
                    (window, accepts, offer, source_actions)
                };
                if let Some(offer) = offer {
                    if accepts {
                        offer_accept_uri(&offer, serial, offer.version() >= 3, source_actions);
                    } else {
                        offer.accept(serial, None);
                    }
                }
                if let Some(window) = window {
                    state
                        .events
                        .borrow_mut()
                        .push(RuntimeEvent::Window(WindowEvent::DndEnter {
                            window,
                            x,
                            y,
                            accepts_uri_list: accepts,
                        }));
                }
            }
            wl_data_device::Event::Selection { .. } => {
                let mut host = state.host.borrow_mut();
                if let Some(pending) = host.pending_offer.take() {
                    pending.offer.destroy();
                }
                if let Some(current) = host.dnd_offer.take() {
                    if current.window.is_none() {
                        current.offer.destroy();
                    } else {
                        host.dnd_offer = Some(current);
                    }
                }
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                let window = {
                    let mut host = state.host.borrow_mut();
                    if let Some(current) = host.dnd_offer.as_mut() {
                        current.x = x;
                        current.y = y;
                        current.window
                    } else {
                        None
                    }
                };
                if let Some(window) = window {
                    state
                        .events
                        .borrow_mut()
                        .push(RuntimeEvent::Window(WindowEvent::DndMotion {
                            window,
                            x,
                            y,
                        }));
                }
            }
            wl_data_device::Event::Leave => {
                let (window, offer) = {
                    let mut host = state.host.borrow_mut();
                    let state = host.dnd_offer.take();
                    match state {
                        Some(current) => (current.window, Some(current.offer)),
                        None => (None, None),
                    }
                };
                if let Some(offer) = offer {
                    offer.destroy();
                }
                if let Some(window) = window {
                    state
                        .events
                        .borrow_mut()
                        .push(RuntimeEvent::Window(WindowEvent::DndLeave { window }));
                }
            }
            wl_data_device::Event::Drop => {
                let Some(current) = state.host.borrow_mut().dnd_offer.take() else {
                    return;
                };
                let Some(window) = current.window else {
                    current.offer.destroy();
                    return;
                };
                if !current.accepted {
                    current.offer.destroy();
                    return;
                }
                let action = if current.action_received {
                    current.action
                } else {
                    DragAction::Move
                };
                let x = current.x;
                let y = current.y;
                let offer = current.offer;
                let finish = offer.version() >= 3
                    && current.action_received
                    && current.action != DragAction::None;
                let Ok((reader, writer)) = std::io::pipe() else {
                    offer.destroy();
                    return;
                };
                offer.receive(URI_LIST_MIME.to_string(), writer.as_fd());
                drop(writer);
                if finish {
                    offer.finish();
                }
                offer.destroy();
                let sender = state.sender.clone();
                let _ = std::thread::Builder::new()
                    .name("tinshell-app-dnd-drop".to_string())
                    .spawn(move || {
                        let mut payload = String::new();
                        let mut reader = reader;
                        let _ = reader
                            .by_ref()
                            .take(MAX_DND_DROP_BYTES as u64 + 1)
                            .read_to_string(&mut payload);
                        if payload.len() > MAX_DND_DROP_BYTES {
                            payload.clear();
                        }
                        let paths = parse_file_list(&payload);
                        let _ = sender.send(RuntimeEvent::Window(WindowEvent::DndDrop {
                            window,
                            x,
                            y,
                            paths,
                            action,
                        }));
                    });
            }
            _ => {}
        }
    }

    event_created_child!(LoopData, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

fn offer_accept_uri(
    offer: &wl_data_offer::WlDataOffer,
    serial: u32,
    actions: bool,
    source_actions: wl_data_device_manager::DndAction,
) {
    if actions {
        let supported = source_actions
            & (wl_data_device_manager::DndAction::Copy | wl_data_device_manager::DndAction::Move);
        if !supported.is_empty() {
            let preferred = if supported.contains(wl_data_device_manager::DndAction::Move) {
                wl_data_device_manager::DndAction::Move
            } else {
                wl_data_device_manager::DndAction::Copy
            };
            offer.set_actions(supported, preferred);
        }
    }
    offer.accept(serial, Some(URI_LIST_MIME.to_string()));
}

const MAX_DND_DROP_BYTES: usize = crate::clipboard::MAX_FILE_LIST_BYTES;

impl Dispatch<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1, ()> for LoopData {
    fn event(
        _state: &mut Self,
        _manager: &ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
        _event: ext_background_effect_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1, ()> for LoopData {
    fn event(
        _state: &mut Self,
        _surface: &ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
        _event: ext_background_effect_surface_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_session_lock_manager_v1::ExtSessionLockManagerV1, ()> for LoopData {
    fn event(
        _state: &mut Self,
        _manager: &ext_session_lock_manager_v1::ExtSessionLockManagerV1,
        _event: ext_session_lock_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_session_lock_v1::ExtSessionLockV1, ()> for LoopData {
    fn event(
        state: &mut Self,
        _lock: &ext_session_lock_v1::ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if matches!(event, ext_session_lock_v1::Event::Finished) {
            let windows: Vec<WindowId> = {
                let host = state.host.borrow();
                host.windows
                    .iter()
                    .filter(|(_, window)| window.lock_surface.is_some())
                    .map(|(id, _)| *id)
                    .collect()
            };
            for window in windows {
                state
                    .events
                    .borrow_mut()
                    .push(RuntimeEvent::Window(WindowEvent::Close(window)));
            }
        }
    }
}

impl Dispatch<ext_session_lock_surface_v1::ExtSessionLockSurfaceV1, WindowId> for LoopData {
    fn event(
        state: &mut Self,
        surface: &ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            surface.ack_configure(serial);
            {
                let mut host = state.host.borrow_mut();
                let Some(window) = host.windows.get_mut(id) else {
                    return;
                };
                window.width = width;
                window.height = height;
                window.configured = true;
            }
            state
                .events
                .borrow_mut()
                .push(RuntimeEvent::Window(WindowEvent::Configure {
                    window: *id,
                    width,
                    height,
                }));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for LoopData {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == "zxdg_output_manager_v1" {
                    let mut host = state.host.borrow_mut();
                    if host.xdg_output_manager.is_some() || host.registry.is_none() {
                        return;
                    }
                    let manager: zxdg_output_manager_v1::ZxdgOutputManagerV1 =
                        registry.bind(name, version.min(3), qh, ());
                    let outputs: Vec<(OutputId, wl_output::WlOutput)> = host
                        .outputs
                        .iter()
                        .map(|(id, output)| (*id, output.clone()))
                        .collect();
                    for (id, output) in outputs {
                        let xdg_output = manager.get_xdg_output(&output, qh, id);
                        host.xdg_outputs.insert(id, xdg_output);
                    }
                    host.xdg_output_manager = Some(manager);
                    return;
                }
                if interface != "wl_output" {
                    return;
                }
                let mut host = state.host.borrow_mut();
                if host.output_globals.contains_key(&name) || host.registry.is_none() {
                    return;
                }
                let id = OutputId(host.next_output_id + 1);
                host.next_output_id += 1;
                let output: wl_output::WlOutput = registry.bind(name, version.min(4), qh, id);
                let xdg_output = host
                    .xdg_output_manager
                    .as_ref()
                    .map(|manager| manager.get_xdg_output(&output, qh, id));
                host.output_globals.insert(name, id);
                host.pending_outputs.insert(id);
                host.outputs.insert(id, output);
                if let Some(xdg_output) = xdg_output {
                    host.xdg_outputs.insert(id, xdg_output);
                }
                host.output_info.insert(
                    id,
                    OutputInfo {
                        id,
                        ..OutputInfo::default()
                    },
                );
                host.output_revision = host.output_revision.wrapping_add(1);
            }
            wl_registry::Event::GlobalRemove { name } => {
                let removed = {
                    let mut host = state.host.borrow_mut();
                    let Some(id) = host.output_globals.remove(&name) else {
                        return;
                    };
                    host.pending_outputs.remove(&id);
                    if let Some(xdg_output) = host.xdg_outputs.remove(&id) {
                        xdg_output.destroy();
                    }
                    let output = host.outputs.remove(&id);
                    let info = host.output_info.remove(&id).unwrap_or(OutputInfo {
                        id,
                        ..OutputInfo::default()
                    });
                    host.output_revision = host.output_revision.wrapping_add(1);
                    (output, info)
                };
                if let Some(output) = removed.0
                    && output.version() >= 3
                {
                    output.release();
                }
                state
                    .events
                    .borrow_mut()
                    .push(RuntimeEvent::Output(OutputEvent {
                        output: removed.1,
                        change: OutputChange::Removed,
                    }));
            }
            _ => {}
        }
    }
}

delegate_noop!(LoopData: ignore wl_compositor::WlCompositor);
delegate_noop!(LoopData: ignore wl_surface::WlSurface);
delegate_noop!(LoopData: ignore wl_shm::WlShm);
delegate_noop!(LoopData: ignore wl_shm_pool::WlShmPool);
delegate_noop!(LoopData: ignore wl_region::WlRegion);

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for LoopData {
    fn event(
        _state: &mut Self,
        _buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        released: &Arc<AtomicBool>,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_buffer::Event::Release) {
            released.store(true, Ordering::Release);
        }
    }
}
delegate_noop!(LoopData: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(LoopData: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(LoopData: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(LoopData: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, WindowId> for LoopData {
    fn event(
        state: &mut Self,
        surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                surface.ack_configure(serial);
                let resolved = {
                    let mut host = state.host.borrow_mut();
                    let Some(window) = host.windows.get_mut(id) else {
                        return;
                    };
                    let mut resolved_width = width;
                    let mut resolved_height = height;
                    if let WindowKind::Layer(spec) = &window.spec.kind {
                        resolved_width = match spec.width {
                            tinshell_window::SurfaceDimension::Px(value) => value,
                            tinshell_window::SurfaceDimension::Auto => {
                                if resolved_width == 0 {
                                    window.width
                                } else {
                                    resolved_width
                                }
                            }
                        };
                        resolved_height = match spec.height {
                            tinshell_window::SurfaceDimension::Px(value) => value,
                            tinshell_window::SurfaceDimension::Auto => {
                                if resolved_height == 0 {
                                    window.height
                                } else {
                                    resolved_height
                                }
                            }
                        };
                    }
                    window.width = resolved_width;
                    window.height = resolved_height;
                    window.configured = true;
                    window.size_pending = false;
                    // ack_configure is double-buffered: force the next present
                    // to commit the current buffer so the new size applies.
                    window.last_frame = None;
                    (resolved_width, resolved_height)
                };
                state
                    .events
                    .borrow_mut()
                    .push(RuntimeEvent::Window(WindowEvent::Configure {
                        window: *id,
                        width: resolved.0,
                        height: resolved.1,
                    }));
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state
                    .events
                    .borrow_mut()
                    .push(RuntimeEvent::Window(WindowEvent::Close(*id)));
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for LoopData {
    fn event(
        _state: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, WindowId> for LoopData {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            let resolved = {
                let mut host = state.host.borrow_mut();
                let Some(window) = host.windows.get_mut(id) else {
                    return;
                };
                let (width, height) = match &window.spec.kind {
                    WindowKind::Xdg { size, .. } => resolve_xdg_size(
                        size,
                        window.toplevel_configure.take(),
                        (window.width, window.height),
                    ),
                    _ => (window.width, window.height),
                };
                window.width = width;
                window.height = height;
                window.configured = true;
                // ack_configure is double-buffered: force the next present
                // to commit the current buffer so the new configure applies.
                window.last_frame = None;
                (width, height)
            };
            state
                .events
                .borrow_mut()
                .push(RuntimeEvent::Window(WindowEvent::Configure {
                    window: *id,
                    width: resolved.0,
                    height: resolved.1,
                }));
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, WindowId> for LoopData {
    fn event(
        state: &mut Self,
        _toplevel: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                let mut host = state.host.borrow_mut();
                if let Some(window) = host.windows.get_mut(id) {
                    window.toplevel_configure = Some((width.max(0) as u32, height.max(0) as u32));
                }
            }
            xdg_toplevel::Event::Close => {
                state
                    .events
                    .borrow_mut()
                    .push(RuntimeEvent::Window(WindowEvent::Close(*id)));
            }
            _ => {}
        }
    }
}
