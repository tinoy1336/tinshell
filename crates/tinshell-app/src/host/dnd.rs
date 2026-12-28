use super::*;

pub(super) struct DragSourceData {
    pub(super) window: WindowId,
    pub(super) uri_list: Vec<u8>,
    pub(super) gnome: Vec<u8>,
    pub(super) text: Option<Vec<u8>>,
}

impl DragSourceData {
    pub(super) fn payload_for(&self, mime_type: &str) -> Vec<u8> {
        if mime_type == GNOME_COPIED_FILES_MIME {
            self.gnome.clone()
        } else if mime_type == TEXT_PLAIN_UTF8_MIME {
            self.text.clone().unwrap_or_default()
        } else {
            self.uri_list.clone()
        }
    }
}

pub(super) struct DragIconState {
    pub(super) surface: wl_surface::WlSurface,
    pub(super) slot: ShmSlot,
}

impl DragIconState {
    pub(super) fn commit_buffer(&self) {
        let width = self.slot.geometry.width as i32;
        let height = self.slot.geometry.height as i32;
        self.surface.set_buffer_scale(1);
        self.surface.attach(Some(&self.slot.buffer), 0, 0);
        self.surface.damage(0, 0, width, height);
        self.surface.commit();
    }
}

pub(super) struct ActiveDragSource {
    pub(super) source: wl_data_source::WlDataSource,
    pub(super) icon: Option<DragIconState>,
    pub(super) action: DragAction,
    pub(super) dropped: bool,
}

pub(super) struct DndOfferState {
    pub(super) offer: wl_data_offer::WlDataOffer,
    pub(super) mimes: Vec<String>,
    pub(super) window: Option<WindowId>,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) serial: u32,
    pub(super) action: DragAction,
    pub(super) action_received: bool,
    pub(super) source_actions: wl_data_device_manager::DndAction,
    pub(super) source_actions_received: bool,
    pub(super) accepted: bool,
}

impl DndOfferState {
    pub(super) fn new(offer: wl_data_offer::WlDataOffer) -> Self {
        Self {
            offer,
            mimes: Vec::new(),
            window: None,
            x: 0.0,
            y: 0.0,
            serial: 0,
            action: DragAction::None,
            action_received: false,
            source_actions: wl_data_device_manager::DndAction::empty(),
            source_actions_received: false,
            accepted: false,
        }
    }
}

pub(super) fn drag_action_from_wl(
    action: wayland_client::WEnum<wl_data_device_manager::DndAction>,
) -> DragAction {
    match action {
        wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Copy) => DragAction::Copy,
        wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Move) => DragAction::Move,
        wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Ask) => DragAction::Ask,
        _ => DragAction::None,
    }
}

pub(super) fn cleanup_drag_icon(icon: DragIconState) {
    icon.slot.buffer.destroy();
    let _ = fs::remove_file(&icon.slot.path);
    icon.surface.destroy();
}

pub(super) fn create_drag_icon(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    origin: WindowId,
    image: &ImageSurface,
) -> Result<DragIconState, HostError> {
    let compositor = shared.compositor.clone().ok_or(HostError::NotConnected)?;
    let shm = shared.shm.clone().ok_or(HostError::NotConnected)?;
    image.flush();
    let width = image.width();
    let height = image.height();
    if width <= 0 || height <= 0 {
        return Err(HostError::Shm("empty drag icon".to_string()));
    }
    let stride = image.stride();
    let geometry = SlotGeometry {
        width: width as u32,
        height: height as u32,
        stride,
        len: (stride as usize).saturating_mul(height as usize),
    };
    shared.drag_icon_generation += 1;
    let generation = shared.drag_icon_generation;
    let mut slot = create_slot(&shm, qh, shm_dir, origin, generation, geometry)?;
    let mut write = None;
    image
        .with_data(|data| {
            write = Some(slot.mapping.write(data));
        })
        .map_err(|error| HostError::Shm(error.to_string()))?;
    write.ok_or_else(|| HostError::Shm("surface data unavailable".to_string()))??;
    slot.released.store(false, Ordering::Release);
    slot.current = true;
    let surface = compositor.create_surface(qh, ());
    Ok(DragIconState { surface, slot })
}

pub(crate) struct DragRequest<'a> {
    pub(crate) origin: WindowId,
    pub(crate) serial: u32,
    pub(crate) paths: &'a [String],
    pub(crate) text: Option<&'a str>,
    pub(crate) icon: &'a ImageSurface,
}

pub(crate) fn start_drag(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    request: DragRequest<'_>,
) -> Result<(), HostError> {
    let DragRequest {
        origin,
        serial,
        paths,
        text,
        icon,
    } = request;
    if paths.is_empty() {
        return Err(HostError::Protocol("drag has no paths".to_string()));
    }
    let manager = shared
        .data_device_manager
        .clone()
        .ok_or_else(|| HostError::Global("wl_data_device_manager".to_string()))?;
    let device = shared
        .data_device
        .clone()
        .ok_or_else(|| HostError::Global("wl_data_device".to_string()))?;
    let origin_surface = shared
        .windows
        .get(&origin)
        .ok_or(HostError::UnknownWindow(origin))?
        .surface
        .clone();
    let serial = if serial != 0 {
        serial
    } else {
        shared
            .pointer_press_serial
            .ok_or_else(|| HostError::Protocol("drag has no press serial".to_string()))?
    };
    let data = DragSourceData {
        window: origin,
        uri_list: uri_list_payload(paths).into_bytes(),
        gnome: gnome_copied_files_payload(paths, false).into_bytes(),
        text: text.map(|value| value.as_bytes().to_vec()),
    };
    let source = manager.create_data_source(qh, data);
    source.offer(URI_LIST_MIME.to_string());
    source.offer(GNOME_COPIED_FILES_MIME.to_string());
    if text.is_some() {
        source.offer(TEXT_PLAIN_UTF8_MIME.to_string());
    }
    if source.version() >= 3 {
        source.set_actions(
            wl_data_device_manager::DndAction::Copy | wl_data_device_manager::DndAction::Move,
        );
    }
    let icon_state = match create_drag_icon(shared, qh, shm_dir, origin, icon) {
        Ok(icon) => icon,
        Err(error) => {
            source.destroy();
            return Err(error);
        }
    };
    if let Some(previous) = shared.active_drag_source.take() {
        previous.source.destroy();
        if let Some(icon) = previous.icon {
            cleanup_drag_icon(icon);
        }
    }
    device.start_drag(
        Some(&source),
        &origin_surface,
        Some(&icon_state.surface),
        serial,
    );
    icon_state.commit_buffer();
    shared.active_drag_source = Some(ActiveDragSource {
        source,
        icon: Some(icon_state),
        action: DragAction::None,
        dropped: false,
    });
    Ok(())
}
