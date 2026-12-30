//! Layer-shell and XDG window hosting through a Wayland connection.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::io::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cairo::ImageSurface;
use tinshell_window::session_lock_protocol::{
    ext_session_lock_manager_v1, ext_session_lock_surface_v1, ext_session_lock_v1,
};
use tinshell_window::{CursorRole, InputRegion, KeyboardInteractivity, WindowKind, WindowSpec};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
        wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat,
        wl_shm, wl_shm_pool, wl_surface, wl_touch,
    },
};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1, ext_background_effect_surface_v1,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1,
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use xkbcommon::xkb::{
    self, Context as XkbContext, KEYMAP_COMPILE_NO_FLAGS, KEYMAP_FORMAT_TEXT_V1, KeyDirection,
    Keymap, State as XkbState,
};

use crate::clipboard::{
    GNOME_COPIED_FILES_MIME, TEXT_PLAIN_UTF8_MIME, URI_LIST_MIME, gnome_copied_files_payload,
    parse_file_list, uri_list_payload,
};
use crate::event::{
    AxisSource, DragAction, InputSource, KeyModifiers, OutputChange, OutputEvent, OutputId,
    OutputInfo, OutputTransform, PointerKind, RuntimeEvent, TouchPhase, WindowEvent, WindowId,
};
use crate::runtime::LoopData;

/// Host creation and buffer failures.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("wayland is not connected")]
    NotConnected,
    #[error("wayland global unavailable: {0}")]
    Global(String),
    #[error("wayland protocol error: {0}")]
    Protocol(String),
    #[error("window {0:?} is not configured")]
    NotConfigured(WindowId),
    #[error("unknown window {0:?}")]
    UnknownWindow(WindowId),
    #[error("window role is not hostable: {0}")]
    UnsupportedRole(String),
    #[error("shm buffer failed: {0}")]
    Shm(String),
    #[error("host io failed: {0}")]
    Io(#[from] std::io::Error),
}

pub(crate) mod surface;
use surface::*;

struct HostWindow {
    surface: wl_surface::WlSurface,
    background_effect: Option<ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1>,
    layer_surface: Option<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    xdg_toplevel: Option<xdg_toplevel::XdgToplevel>,
    lock_surface: Option<ext_session_lock_surface_v1::ExtSessionLockSurfaceV1>,
    lock_output: Option<OutputId>,
    spec: WindowSpec,
    width: u32,
    height: u32,
    buffer_scale: i32,
    configured: bool,
    visible: bool,
    slots: Vec<ShmSlot>,
    current_slot: Option<usize>,
    last_frame: Option<FrameSignature>,
    size_pending: bool,
    pending: PendingLayerChanges,
    toplevel_configure: Option<(u32, u32)>,
    buffer_generation: u64,
}

impl HostWindow {
    fn current_buffer(&self) -> Option<&wl_buffer::WlBuffer> {
        self.current_slot
            .and_then(|index| self.slots.get(index))
            .map(|slot| &slot.buffer)
    }
}

/// Margin, input and blur updates staged until the new-size buffer commits so
/// the settled extent and its regions apply together.
#[derive(Default)]
struct PendingLayerChanges {
    margins: Option<tinshell_window::Margins>,
    input_region: Option<InputRegion>,
    blur_region: Option<InputRegion>,
}

impl PendingLayerChanges {
    fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    fn is_empty(&self) -> bool {
        self.margins.is_none() && self.input_region.is_none() && self.blur_region.is_none()
    }
}

mod dispatch;
mod dnd;
mod input;
mod keys;

use dnd::*;
use keys::*;

pub(crate) use dnd::{DragRequest, start_drag};
#[cfg(test)]
pub(crate) use keys::arm_test_repeat;
pub(crate) use keys::{emit_due_key_repeats, has_active_key_repeat, key_repeat_wait};

#[derive(Default)]
pub(crate) struct HostShared {
    registry: Option<wl_registry::WlRegistry>,
    pub(crate) compositor: Option<wl_compositor::WlCompositor>,
    pub(crate) shm: Option<wl_shm::WlShm>,
    pub(crate) layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    pub(crate) wm_base: Option<xdg_wm_base::XdgWmBase>,
    session_lock_manager: Option<ext_session_lock_manager_v1::ExtSessionLockManagerV1>,
    background_effect_manager:
        Option<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1>,
    shm_dir: PathBuf,
    cursor_shape_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor_shape_device: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    cursor_shape: CursorShapeState,
    session_lock: Option<ext_session_lock_v1::ExtSessionLockV1>,
    session_lock_locked: bool,
    session_lock_unlock_sent: bool,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    touch: Option<wl_touch::WlTouch>,
    pointer_focus: Option<WindowId>,
    pointer_position: (f64, f64),
    axis_source: AxisSource,
    axis_pending_x: f64,
    axis_pending_y: f64,
    axis_stop_pending: bool,
    axis_discrete: bool,
    axis_has_pending: bool,
    axis_time_ms: Option<u32>,
    axis_clock_anchor: Option<(u32, u64)>,
    axis_last_mapped_ms: Option<u64>,
    keyboard_focus: Option<WindowId>,
    data_device_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    data_device: Option<wl_data_device::WlDataDevice>,
    dnd_offer: Option<DndOfferState>,
    pending_offer: Option<DndOfferState>,
    active_drag_source: Option<ActiveDragSource>,
    drag_icon_generation: u64,
    pointer_press_serial: Option<u32>,
    touches: HashMap<i32, (WindowId, f64, f64)>,
    xkb_context: Option<XkbContext>,
    xkb_state: Option<XkbState>,
    modifiers: KeyModifiers,
    key_repeat: KeyRepeat,
    outputs: HashMap<OutputId, wl_output::WlOutput>,
    xdg_output_manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    xdg_outputs: HashMap<OutputId, zxdg_output_v1::ZxdgOutputV1>,
    output_globals: HashMap<u32, OutputId>,
    pending_outputs: HashSet<OutputId>,
    output_info: HashMap<OutputId, OutputInfo>,
    pub(crate) output_revision: u64,
    next_output_id: u32,
    windows: HashMap<WindowId, HostWindow>,
    next_id: u32,
}

impl HostShared {
    fn active_offer_mut(
        &mut self,
        offer: &wl_data_offer::WlDataOffer,
    ) -> Option<&mut DndOfferState> {
        let matches_pending = self
            .pending_offer
            .as_ref()
            .is_some_and(|current| current.offer.id() == offer.id());
        if matches_pending {
            return self.pending_offer.as_mut();
        }
        let matches_active = self
            .dnd_offer
            .as_ref()
            .is_some_and(|current| current.offer.id() == offer.id());
        if matches_active {
            return self.dnd_offer.as_mut();
        }
        None
    }

    fn reset_axis_frame(&mut self) {
        self.axis_pending_x = 0.0;
        self.axis_pending_y = 0.0;
        self.axis_stop_pending = false;
        self.axis_discrete = false;
        self.axis_has_pending = false;
        self.axis_time_ms = None;
        self.axis_clock_anchor = None;
        self.axis_last_mapped_ms = None;
        self.axis_source = AxisSource::Unknown;
    }

    /// Map a Wayland axis timestamp onto the runtime millisecond clock while
    /// preserving protocol spacing across batched frame dispatch.
    fn map_axis_timestamp(&mut self, wl_time: u32, now_ms: u64) -> u64 {
        let anchor = match self.axis_clock_anchor {
            Some(anchor) if wl_time.wrapping_sub(anchor.0) <= 5_000 => anchor,
            _ => {
                let anchor = (wl_time, now_ms);
                self.axis_clock_anchor = Some(anchor);
                anchor
            }
        };
        let elapsed = wl_time.wrapping_sub(anchor.0) as u64;
        let candidate = anchor.1.saturating_add(elapsed);
        let previous = self.axis_last_mapped_ms.unwrap_or(0);
        let mapped = if candidate <= previous && now_ms > previous {
            now_ms
        } else {
            candidate.max(previous)
        };
        self.axis_last_mapped_ms = Some(mapped);
        mapped
    }

    /// Drain one pending pointer axis frame into up to two pointer events: a
    /// motion event carrying any delta and a separate stop event.
    fn take_axis_frame(&mut self, now_ms: u64) -> (Option<PointerKind>, Option<PointerKind>) {
        let dx = std::mem::take(&mut self.axis_pending_x);
        let dy = std::mem::take(&mut self.axis_pending_y);
        let stop = std::mem::take(&mut self.axis_stop_pending);
        let pending = std::mem::take(&mut self.axis_has_pending);
        let discrete = std::mem::take(&mut self.axis_discrete);
        let axis_time = self.axis_time_ms.take();
        let mut source = self.axis_source;
        if discrete {
            source = AxisSource::Wheel;
        } else if source == AxisSource::Unknown && (dx.fract() != 0.0 || dy.fract() != 0.0) {
            source = AxisSource::Finger;
        }
        let mut first = None;
        let mut second = None;
        if source.is_touchpad() && (pending || stop) {
            let mapped = axis_time
                .map(|time| self.map_axis_timestamp(time, now_ms))
                .unwrap_or_else(|| now_ms.max(self.axis_last_mapped_ms.unwrap_or(now_ms)));
            if stop {
                if dx != 0.0 || dy != 0.0 {
                    first = Some(PointerKind::ScrollAxis {
                        dx,
                        dy,
                        source,
                        stop: false,
                        timestamp_ms: mapped,
                    });
                }
                second = Some(PointerKind::ScrollAxis {
                    dx: 0.0,
                    dy: 0.0,
                    source,
                    stop: true,
                    timestamp_ms: mapped.max(now_ms),
                });
                self.axis_clock_anchor = None;
                self.axis_last_mapped_ms = None;
                self.axis_source = AxisSource::Unknown;
            } else {
                first = Some(PointerKind::ScrollAxis {
                    dx,
                    dy,
                    source,
                    stop: false,
                    timestamp_ms: mapped,
                });
            }
        } else if !source.is_touchpad() && (dx != 0.0 || dy != 0.0) {
            first = Some(PointerKind::Axis { dx, dy });
        }
        (first, second)
    }
}

/// Send the destructor matching whether the compositor sent `locked`.
/// Returns true when a lock object existed and a request was sent.
pub(crate) fn release_session_lock(shared: &mut HostShared) -> bool {
    if shared.session_lock_unlock_sent {
        return false;
    }
    let Some(lock) = shared.session_lock.take() else {
        return false;
    };
    if shared.session_lock_locked {
        lock.unlock_and_destroy();
    } else {
        lock.destroy();
    }
    shared.session_lock_locked = false;
    shared.session_lock_unlock_sent = true;
    true
}

impl Drop for HostShared {
    fn drop(&mut self) {
        if let Some(active) = self.active_drag_source.take() {
            active.source.destroy();
            if let Some(icon) = active.icon {
                cleanup_drag_icon(icon);
            }
        }
        if let Some(offer) = self.dnd_offer.take() {
            offer.offer.destroy();
        }
        if let Some(offer) = self.pending_offer.take() {
            offer.offer.destroy();
        }
        release_session_lock(self);
        if let Some(seat) = self.seat.take()
            && seat.version() >= 5
        {
            seat.release();
        }
        let mut paths: Vec<PathBuf> = Vec::new();
        for window in self.windows.values() {
            paths.extend(window.slots.iter().map(|slot| slot.path.clone()));
        }
        for path in paths {
            let _ = fs::remove_file(path);
        }
    }
}

/// Bind the globals needed for layer and card windows.
pub(crate) fn bind_globals(
    connection: &Connection,
) -> Result<
    (
        QueueHandle<LoopData>,
        HostShared,
        wayland_client::EventQueue<LoopData>,
    ),
    HostError,
> {
    let (globals, queue) = registry_queue_init::<LoopData>(connection)
        .map_err(|error| HostError::Global(error.to_string()))?;
    let qh = queue.handle();
    let compositor = globals
        .bind::<wl_compositor::WlCompositor, LoopData, ()>(&qh, 1..=6, ())
        .map_err(|error| HostError::Global(format!("wl_compositor: {error}")))?;
    let shm = globals
        .bind::<wl_shm::WlShm, LoopData, ()>(&qh, 1..=2, ())
        .map_err(|error| HostError::Global(format!("wl_shm: {error}")))?;
    let layer_shell = globals
        .bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, LoopData, ()>(&qh, 3..=4, ())
        .map_err(|error| HostError::Global(format!("zwlr_layer_shell_v1: {error}")))?;
    let wm_base = globals
        .bind::<xdg_wm_base::XdgWmBase, LoopData, ()>(&qh, 1..=6, ())
        .map_err(|error| HostError::Global(format!("xdg_wm_base: {error}")))?;
    let session_lock_manager = globals
        .bind::<ext_session_lock_manager_v1::ExtSessionLockManagerV1, LoopData, ()>(&qh, 1..=1, ())
        .ok();
    let background_effect_manager = globals
        .bind::<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1, LoopData, ()>(
            &qh,
            1..=1,
            (),
        )
        .ok();
    let cursor_shape_manager = globals
        .bind::<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1, LoopData, ()>(&qh, 1..=1, ())
        .ok();
    let xdg_output_manager = globals
        .bind::<zxdg_output_manager_v1::ZxdgOutputManagerV1, LoopData, ()>(&qh, 1..=3, ())
        .ok();
    let seat = globals
        .bind::<wl_seat::WlSeat, LoopData, ()>(&qh, 1..=7, ())
        .ok();
    let data_device_manager = globals
        .bind::<wl_data_device_manager::WlDataDeviceManager, LoopData, ()>(&qh, 1..=3, ())
        .ok();
    let data_device = data_device_manager
        .as_ref()
        .zip(seat.as_ref())
        .map(|(manager, seat)| manager.get_data_device(seat, &qh, ()));
    let registry = globals.registry().clone();
    let mut shared = HostShared {
        registry: Some(registry.clone()),
        compositor: Some(compositor),
        shm: Some(shm),
        layer_shell: Some(layer_shell),
        wm_base: Some(wm_base),
        session_lock_manager,
        background_effect_manager,
        shm_dir: std::env::temp_dir().join(format!("v2-shm-{}", std::process::id())),
        cursor_shape_manager,
        cursor_shape_device: None,
        cursor_shape: CursorShapeState::default(),
        session_lock: None,
        session_lock_locked: false,
        session_lock_unlock_sent: false,
        seat,
        pointer: None,
        keyboard: None,
        touch: None,
        pointer_focus: None,
        pointer_position: (0.0, 0.0),
        axis_source: AxisSource::Unknown,
        axis_pending_x: 0.0,
        axis_pending_y: 0.0,
        axis_stop_pending: false,
        axis_discrete: false,
        axis_has_pending: false,
        axis_time_ms: None,
        axis_clock_anchor: None,
        axis_last_mapped_ms: None,
        keyboard_focus: None,
        data_device_manager,
        data_device,
        dnd_offer: None,
        pending_offer: None,
        active_drag_source: None,
        drag_icon_generation: 0,
        pointer_press_serial: None,
        touches: HashMap::new(),
        xkb_context: None,
        xkb_state: None,
        modifiers: KeyModifiers::default(),
        key_repeat: KeyRepeat::default(),
        outputs: HashMap::new(),
        xdg_output_manager,
        xdg_outputs: HashMap::new(),
        output_globals: HashMap::new(),
        pending_outputs: HashSet::new(),
        output_info: HashMap::new(),
        output_revision: 0,
        next_output_id: 0,
        windows: HashMap::new(),
        next_id: 0,
    };
    for global in globals.contents().clone_list() {
        if global.interface != "wl_output" {
            continue;
        }
        let id = OutputId(shared.next_output_id + 1);
        shared.next_output_id += 1;
        let output: wl_output::WlOutput =
            registry.bind(global.name, global.version.min(4), &qh, id);
        let xdg_output = shared
            .xdg_output_manager
            .as_ref()
            .map(|manager| manager.get_xdg_output(&output, &qh, id));
        shared.output_globals.insert(global.name, id);
        shared.pending_outputs.insert(id);
        shared.outputs.insert(id, output);
        if let Some(xdg_output) = xdg_output {
            shared.xdg_outputs.insert(id, xdg_output);
        }
        shared.output_info.insert(
            id,
            OutputInfo {
                id,
                ..OutputInfo::default()
            },
        );
        shared.output_revision = shared.output_revision.wrapping_add(1);
    }
    Ok((qh, shared, queue))
}

/// Snapshot the compositor outputs in bind order.
pub(crate) fn outputs(shared: &HostShared) -> Vec<OutputInfo> {
    if shared.output_info.len() <= 1 {
        return shared.output_info.values().cloned().collect();
    }
    let mut ids: Vec<OutputId> = shared.output_info.keys().copied().collect();
    ids.sort();
    ids.into_iter()
        .filter_map(|id| shared.output_info.get(&id).cloned())
        .collect()
}

fn set_blur_region(
    compositor: Option<&wl_compositor::WlCompositor>,
    manager: Option<&ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1>,
    effect: &mut Option<ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1>,
    surface: &wl_surface::WlSurface,
    qh: &QueueHandle<LoopData>,
    region: &InputRegion,
) {
    if region.is_empty() {
        if let Some(effect) = effect {
            effect.set_blur_region(None);
        }
        return;
    }
    let Some(manager) = manager else {
        return;
    };
    let Some(compositor) = compositor else {
        return;
    };
    let effect = match effect {
        Some(effect) => effect.clone(),
        None => {
            let created = manager.get_background_effect(surface, qh, ());
            *effect = Some(created.clone());
            created
        }
    };
    let wl_region = compositor.create_region(qh, ());
    for rect in region.rects() {
        wl_region.add(rect.x, rect.y, rect.width, rect.height);
    }
    effect.set_blur_region(Some(&wl_region));
    wl_region.destroy();
}

fn apply_layer_spec(
    surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    spec: &tinshell_window::LayerSurfaceSpec,
) {
    surface.set_anchor(spec.anchors.to_wlr());
    surface.set_keyboard_interactivity(spec.keyboard.to_wlr());
    let (width, height) = spec.wire_size();
    surface.set_size(width, height);
    surface.set_exclusive_zone(spec.exclusive_zone);
    surface.set_margin(
        spec.margins.top,
        spec.margins.right,
        spec.margins.bottom,
        spec.margins.left,
    );
}

fn resolve_xdg_size(
    rules: &tinshell_window::WindowSizeRules,
    toplevel_configure: Option<(u32, u32)>,
    current: (u32, u32),
) -> (u32, u32) {
    match toplevel_configure {
        Some((width, height)) if width > 0 && height > 0 => (width, height),
        _ => rules.resolve(
            (current.0 > 0).then_some(current.0),
            (current.1 > 0).then_some(current.1),
        ),
    }
}

/// Create a layer or XDG window and request its first configure.
pub(crate) fn create_window(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    spec: WindowSpec,
    scale: i32,
) -> Result<WindowId, HostError> {
    let compositor = shared.compositor.clone().ok_or(HostError::NotConnected)?;
    let background_effect_manager = shared.background_effect_manager.clone();
    let surface = compositor.create_surface(qh, ());
    shared.next_id += 1;
    let id = WindowId(shared.next_id);
    let mut window = HostWindow {
        surface: surface.clone(),
        background_effect: None,
        layer_surface: None,
        xdg_surface: None,
        xdg_toplevel: None,
        lock_surface: None,
        lock_output: None,
        width: 0,
        height: 0,
        buffer_scale: scale.max(1),
        configured: false,
        visible: true,
        slots: Vec::new(),
        current_slot: None,
        last_frame: None,
        size_pending: false,
        pending: PendingLayerChanges::default(),
        toplevel_configure: None,
        buffer_generation: 0,
        spec: spec.clone(),
    };
    surface.set_buffer_scale(window.buffer_scale);
    match &spec.kind {
        WindowKind::Layer(layer_spec) => {
            let layer_shell = shared.layer_shell.clone().ok_or(HostError::NotConnected)?;
            let layer = layer_shell.get_layer_surface(
                &surface,
                None,
                layer_spec.layer.to_wlr(),
                layer_spec.namespace.clone(),
                qh,
                id,
            );
            apply_layer_spec(&layer, layer_spec);
            set_blur_region(
                Some(&compositor),
                background_effect_manager.as_ref(),
                &mut window.background_effect,
                &surface,
                qh,
                &layer_spec.blur_region,
            );
            if let tinshell_window::SurfaceDimension::Px(width) = layer_spec.width {
                window.width = width;
            }
            if let tinshell_window::SurfaceDimension::Px(height) = layer_spec.height {
                window.height = height;
            }
            window.layer_surface = Some(layer);
        }
        WindowKind::Xdg {
            app_id,
            title,
            size,
        } => {
            let wm_base = shared.wm_base.clone().ok_or(HostError::NotConnected)?;
            let xdg_surface = wm_base.get_xdg_surface(&surface, qh, id);
            let toplevel = xdg_surface.get_toplevel(qh, id);
            toplevel.set_app_id(app_id.clone());
            toplevel.set_title(title.clone());
            let (width, height) = size.resolve(None, None);
            window.width = width;
            window.height = height;
            window.xdg_surface = Some(xdg_surface);
            window.xdg_toplevel = Some(toplevel);
        }
        WindowKind::SessionLock(_) => {
            setup_session_lock_surface(shared, &mut window, qh, &surface, id)?;
        }
        WindowKind::InputPanel { .. } => {
            return Err(HostError::UnsupportedRole("input-panel".to_string()));
        }
    }
    let initial_commit = !matches!(spec.kind, WindowKind::SessionLock(_));
    shared.windows.insert(id, window);
    if initial_commit {
        surface.commit();
    }
    Ok(id)
}

fn setup_session_lock_surface(
    shared: &mut HostShared,
    window: &mut HostWindow,
    qh: &QueueHandle<LoopData>,
    surface: &wl_surface::WlSurface,
    id: WindowId,
) -> Result<(), HostError> {
    let manager = shared
        .session_lock_manager
        .clone()
        .ok_or_else(|| HostError::Global("ext_session_lock_manager_v1".to_string()))?;
    if shared.session_lock.is_none() {
        shared.session_lock = Some(manager.lock(qh, ()));
    }
    let lock = shared
        .session_lock
        .clone()
        .ok_or_else(|| HostError::Protocol("session lock unavailable".to_string()))?;
    let used: HashSet<OutputId> = shared
        .windows
        .values()
        .filter_map(|window| window.lock_output)
        .collect();
    let mut output_ids: Vec<OutputId> = shared
        .outputs
        .keys()
        .copied()
        .filter(|id| !used.contains(id))
        .collect();
    output_ids.sort();
    let output_id = output_ids
        .first()
        .copied()
        .or_else(|| shared.outputs.keys().copied().min())
        .ok_or_else(|| HostError::Global("wl_output".to_string()))?;
    let output = shared
        .outputs
        .get(&output_id)
        .cloned()
        .ok_or_else(|| HostError::Global("wl_output".to_string()))?;
    let output_scale = shared
        .output_info
        .get(&output_id)
        .map(|info| info.scale.max(1))
        .unwrap_or(window.buffer_scale);
    if output_scale != window.buffer_scale {
        window.buffer_scale = output_scale;
        window.surface.set_buffer_scale(output_scale);
    }
    let lock_surface = lock.get_lock_surface(surface, &output, qh, id);
    window.lock_surface = Some(lock_surface);
    window.lock_output = Some(output_id);
    Ok(())
}

/// Apply a wl_surface input region. Empty regions pass pointer input through.
pub(crate) fn set_input_region(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    id: WindowId,
    region: &InputRegion,
) -> Result<(), HostError> {
    let compositor = shared.compositor.clone().ok_or(HostError::NotConnected)?;
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    if window.size_pending {
        window.pending.input_region = Some(region.clone());
        return Ok(());
    }
    let surface = window.surface.clone();
    apply_input_region(&compositor, qh, &surface, region);
    if window.configured && window.current_buffer().is_some() {
        surface.commit();
    }
    Ok(())
}

fn apply_input_region(
    compositor: &wl_compositor::WlCompositor,
    qh: &QueueHandle<LoopData>,
    surface: &wl_surface::WlSurface,
    region: &InputRegion,
) {
    let wl_region = compositor.create_region(qh, ());
    for rect in region.rects() {
        wl_region.add(rect.x, rect.y, rect.width, rect.height);
    }
    surface.set_input_region(Some(&wl_region));
    wl_region.destroy();
}

/// True while a layer resize waits for the compositor configure.
pub(crate) fn window_size_pending(shared: &HostShared, id: WindowId) -> bool {
    shared
        .windows
        .get(&id)
        .is_some_and(|window| window.size_pending)
}

/// Drop the duplicate-frame signature so the next present commits a buffer.
pub(crate) fn force_next_frame(shared: &mut HostShared, id: WindowId) -> Result<(), HostError> {
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    window.last_frame = None;
    Ok(())
}

/// Request a pointer cursor role while the pointer is over a window.
pub(crate) fn set_pointer_cursor(
    shared: &mut HostShared,
    id: WindowId,
    role: CursorRole,
) -> Result<(), HostError> {
    shared
        .windows
        .get(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    let Some(device) = shared.cursor_shape_device.as_ref() else {
        return Ok(());
    };
    if let Some((serial, shape)) = shared.cursor_shape.request(role) {
        device.set_shape(serial, cursor_shape_for(shape));
    }
    Ok(())
}

/// Change a live window's wl_surface buffer scale and force the next frame.
pub(crate) fn set_buffer_scale(
    shared: &mut HostShared,
    id: WindowId,
    scale: i32,
) -> Result<(), HostError> {
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    let scale = scale.max(1);
    if window.buffer_scale == scale {
        return Ok(());
    }
    window.buffer_scale = scale;
    window.surface.set_buffer_scale(scale);
    window.last_frame = None;
    Ok(())
}

fn defer_layer_margins(
    margins_changed: bool,
    size_changed: bool,
    size_pending: bool,
    configured: bool,
    has_buffer: bool,
) -> bool {
    margins_changed && (size_pending || (size_changed && configured && has_buffer))
}

fn defer_layer_regions(size_changed: bool, size_pending: bool) -> bool {
    size_changed || size_pending
}

fn layer_update_in_place(
    old: &tinshell_window::LayerSurfaceSpec,
    new: &tinshell_window::LayerSurfaceSpec,
) -> bool {
    old.namespace == new.namespace
        && old.layer == new.layer
        && old.anchors == new.anchors
        && old.exclusive_zone == new.exclusive_zone
}

fn xdg_update_plan(old: &WindowSpec, new: &WindowSpec) -> Option<Option<String>> {
    let (
        WindowKind::Xdg {
            app_id: new_app,
            title: new_title,
            size: new_size,
        },
        WindowKind::Xdg {
            app_id: old_app,
            title: old_title,
            size: old_size,
        },
    ) = (&new.kind, &old.kind)
    else {
        return None;
    };
    if new_app != old_app || new_size != old_size {
        return None;
    }
    Some((new_title != old_title).then(|| new_title.clone()))
}

/// Apply size, margin, keyboard, blur region and title changes to an existing
/// surface in place so the committed buffer stays mapped.
pub(crate) fn update_window_spec(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    id: WindowId,
    spec: &WindowSpec,
) -> Result<bool, HostError> {
    let compositor = shared.compositor.clone();
    let background_effect_manager = shared.background_effect_manager.clone();
    let shm = shared.shm.clone();
    let shm_dir = shared.shm_dir.clone();
    let Some(window) = shared.windows.get_mut(&id) else {
        return Err(HostError::UnknownWindow(id));
    };
    if let Some(title) = xdg_update_plan(&window.spec, spec) {
        if let Some(title) = title {
            if let Some(toplevel) = window.xdg_toplevel.clone() {
                toplevel.set_title(title);
                if let Some(buffer) = window.current_buffer() {
                    window.surface.attach(Some(buffer), 0, 0);
                }
                window.surface.commit();
            } else {
                return Ok(false);
            }
        }
        window.spec = spec.clone();
        return Ok(true);
    }
    let (WindowKind::Layer(new_layer), WindowKind::Layer(old_layer)) =
        (&spec.kind, &window.spec.kind)
    else {
        return Ok(false);
    };
    let new_layer = new_layer.clone();
    let old_layer = old_layer.clone();
    if !layer_update_in_place(&old_layer, &new_layer) {
        return Ok(false);
    }
    let Some(layer_surface) = window.layer_surface.clone() else {
        return Ok(false);
    };
    let margins_changed = old_layer.margins != new_layer.margins;
    let size_changed = old_layer.width != new_layer.width || old_layer.height != new_layer.height;
    let pending_before = window.size_pending;
    let has_buffer = window.current_buffer().is_some();
    let (width, height) = new_layer.wire_size();
    let preview_staged = size_changed
        && window.configured
        && has_buffer
        && shm.as_ref().is_some_and(|shm| {
            stage_resized_preview(
                window,
                shm,
                qh,
                &shm_dir,
                ResizePreview {
                    id,
                    old_size: old_layer.wire_size(),
                    new_size: (width, height),
                    anchors: new_layer.anchors,
                    old_margins: old_layer.margins,
                    new_margins: new_layer.margins,
                },
            )
            .unwrap_or(false)
        });
    let defer_margins = !preview_staged
        && defer_layer_margins(
            margins_changed,
            size_changed,
            pending_before,
            window.configured,
            has_buffer,
        );
    let defer_regions = defer_layer_regions(size_changed, pending_before);
    if margins_changed {
        if defer_margins {
            window.pending.margins = Some(new_layer.margins);
        } else {
            layer_surface.set_margin(
                new_layer.margins.top,
                new_layer.margins.right,
                new_layer.margins.bottom,
                new_layer.margins.left,
            );
            window.pending.margins = None;
        }
    }
    if size_changed {
        let old_width = window.width;
        let old_height = window.height;
        layer_surface.set_size(width, height);
        window.size_pending = true;
        // Keep a frame matching the new extent for the resize commit so the
        // compositor never stretches the old frame over the new rectangle. A
        // preview buffer carries the old pixels shifted onto the new band; the
        // new-size present then applies pending regions and the real frame.
        if preview_staged {
            if let Some(buffer) = window.current_buffer() {
                let (damage_width, damage_height) = window
                    .current_slot
                    .and_then(|index| window.slots.get(index))
                    .map(|slot| (slot.geometry.width as i32, slot.geometry.height as i32))
                    .unwrap_or((width as i32, height as i32));
                window.surface.attach(Some(buffer), 0, 0);
                window.surface.damage(0, 0, damage_width, damage_height);
            }
        } else if window.configured
            && let Some(buffer) = window.current_buffer()
        {
            window.surface.attach(Some(buffer), 0, 0);
            window
                .surface
                .damage(0, 0, old_width as i32, old_height as i32);
        }
    }
    if old_layer.keyboard != new_layer.keyboard {
        layer_surface.set_keyboard_interactivity(new_layer.keyboard.to_wlr());
    }
    if old_layer.blur_region != new_layer.blur_region {
        if defer_regions {
            window.pending.blur_region = Some(new_layer.blur_region.clone());
        } else {
            let surface = window.surface.clone();
            set_blur_region(
                compositor.as_ref(),
                background_effect_manager.as_ref(),
                &mut window.background_effect,
                &surface,
                qh,
                &new_layer.blur_region,
            );
            window.pending.blur_region = None;
        }
    }
    window.spec = spec.clone();
    window.surface.commit();
    Ok(true)
}

/// Change a window's layer-shell keyboard mode after map.
pub(crate) fn set_keyboard_mode(
    shared: &mut HostShared,
    id: WindowId,
    mode: KeyboardInteractivity,
) -> Result<(), HostError> {
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    let layer = window
        .layer_surface
        .clone()
        .ok_or_else(|| HostError::Protocol(format!("window {id:?} is not a layer window")))?;
    layer.set_keyboard_interactivity(mode.to_wlr());
    if let WindowKind::Layer(spec) = &mut window.spec.kind {
        spec.keyboard = mode;
    }
    window.surface.commit();
    Ok(())
}

fn surface_window(shared: &HostShared, surface: &wl_surface::WlSurface) -> Option<WindowId> {
    shared
        .windows
        .iter()
        .find_map(|(id, window)| (window.surface.id() == surface.id()).then_some(*id))
}

fn output_transform(transform: wl_output::Transform) -> OutputTransform {
    match transform {
        wl_output::Transform::Normal => OutputTransform::Normal,
        wl_output::Transform::_90 => OutputTransform::Rotate90,
        wl_output::Transform::_180 => OutputTransform::Rotate180,
        wl_output::Transform::_270 => OutputTransform::Rotate270,
        wl_output::Transform::Flipped => OutputTransform::Flipped,
        wl_output::Transform::Flipped90 => OutputTransform::Flipped90,
        wl_output::Transform::Flipped180 => OutputTransform::Flipped180,
        wl_output::Transform::Flipped270 => OutputTransform::Flipped270,
        _ => OutputTransform::Unknown(-1),
    }
}

#[cfg(test)]
mod tests;
