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

#[derive(Clone, Copy, PartialEq, Eq)]
struct SlotGeometry {
    width: u32,
    height: u32,
    stride: i32,
    len: usize,
}

struct ShmSlot {
    buffer: wl_buffer::WlBuffer,
    released: Arc<AtomicBool>,
    path: PathBuf,
    _file: File,
    mapping: ShmMapping,
    geometry: SlotGeometry,
    current: bool,
}

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const MAP_SHARED: i32 = 1;

#[allow(unsafe_code)]
unsafe extern "C" {
    fn mmap(
        addr: *mut std::ffi::c_void,
        length: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut std::ffi::c_void;
    fn munmap(addr: *mut std::ffi::c_void, length: usize) -> i32;
}

struct ShmMapping {
    ptr: *mut u8,
    len: usize,
}

impl ShmMapping {
    #[allow(unsafe_code)]
    fn map(file: &File, len: usize) -> Result<Self, HostError> {
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == usize::MAX as *mut std::ffi::c_void {
            return Err(HostError::Io(std::io::Error::last_os_error()));
        }
        Ok(Self {
            ptr: ptr.cast::<u8>(),
            len,
        })
    }

    #[allow(unsafe_code)]
    fn write(&mut self, data: &[u8]) -> Result<(), HostError> {
        if data.len() > self.len {
            return Err(HostError::Shm(format!(
                "frame is {} bytes, slot is {}",
                data.len(),
                self.len
            )));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr, data.len());
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    fn write_signature(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<FrameSignature, HostError> {
        if data.len() > self.len {
            return Err(HostError::Shm(format!(
                "frame is {} bytes, slot is {}",
                data.len(),
                self.len
            )));
        }
        // One pass copies the frame into shared memory and folds its hash.
        let mut hash = 0xcbf29ce484222325u64;
        let chunks = data.chunks_exact(8);
        let remainder = chunks.remainder();
        let mut offset = 0usize;
        for chunk in chunks {
            let mut word = [0u8; 8];
            word.copy_from_slice(chunk);
            unsafe {
                std::ptr::copy_nonoverlapping(chunk.as_ptr(), self.ptr.add(offset), 8);
            }
            offset += 8;
            hash ^= u64::from_le_bytes(word);
            hash = hash.wrapping_mul(0x100000001b3);
            hash ^= hash >> 29;
        }
        if !remainder.is_empty() {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    remainder.as_ptr(),
                    self.ptr.add(offset),
                    remainder.len(),
                );
            }
            for byte in remainder {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51afd7ed558ccd);
        hash ^= hash >> 33;
        Ok(FrameSignature {
            width,
            height,
            hash,
        })
    }
}

impl Drop for ShmMapping {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe {
            munmap(self.ptr.cast(), self.len);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameSignature {
    width: u32,
    height: u32,
    hash: u64,
}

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

const KEY_REPEAT_MAX_CATCHUP: usize = 8;

struct ActiveKeyRepeat {
    window: WindowId,
    keycode: u32,
    keysym: Option<u32>,
    utf8: Option<String>,
    next_due: Instant,
}

struct KeyRepeat {
    rate: i32,
    delay: i32,
    active: Option<ActiveKeyRepeat>,
}

impl Default for KeyRepeat {
    fn default() -> Self {
        Self {
            rate: 0,
            delay: 600,
            active: None,
        }
    }
}

struct RepeatKeyEvent {
    window: WindowId,
    keycode: u32,
    keysym: Option<u32>,
    utf8: Option<String>,
}

impl KeyRepeat {
    fn set_info(&mut self, rate: i32, delay: i32, now: Instant) {
        self.rate = rate.max(0);
        self.delay = delay.max(1);
        if self.rate == 0 {
            self.active = None;
        } else if let Some(active) = &mut self.active {
            active.next_due = now + Duration::from_millis(self.delay as u64);
        }
    }

    fn press(
        &mut self,
        window: WindowId,
        keycode: u32,
        keysym: Option<u32>,
        utf8: Option<String>,
        now: Instant,
    ) {
        self.active = None;
        if self.rate <= 0 {
            return;
        }
        let repeatable = match keysym {
            Some(sym) => is_repeatable_keysym(sym),
            None => utf8
                .as_deref()
                .and_then(|text| text.chars().next())
                .is_some_and(|ch| !ch.is_control()),
        };
        if !repeatable {
            return;
        }
        self.active = Some(ActiveKeyRepeat {
            window,
            keycode,
            keysym,
            utf8,
            next_due: now + Duration::from_millis(self.delay as u64),
        });
    }

    fn release(&mut self, keycode: u32) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.keycode == keycode)
        {
            self.active = None;
        }
    }

    fn focus_lost(&mut self) {
        self.active = None;
    }

    fn next_due(&self) -> Option<Instant> {
        self.active.as_ref().map(|active| active.next_due)
    }

    fn active_window(&self) -> Option<WindowId> {
        self.active.as_ref().map(|active| active.window)
    }

    fn take_due(&mut self, now: Instant) -> Vec<RepeatKeyEvent> {
        let Some(active) = self.active.as_mut() else {
            return Vec::new();
        };
        let period = Duration::from_secs_f64(1.0 / f64::from(self.rate.max(1)));
        let mut events = Vec::new();
        while active.next_due <= now && events.len() < KEY_REPEAT_MAX_CATCHUP {
            events.push(RepeatKeyEvent {
                window: active.window,
                keycode: active.keycode,
                keysym: active.keysym,
                utf8: active.utf8.clone(),
            });
            active.next_due += period;
        }
        if active.next_due <= now {
            active.next_due = now + period;
        }
        events
    }
}

fn is_repeatable_keysym(keysym: u32) -> bool {
    !matches!(keysym, 0xff1b | 0xff09 | 0xfe20)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CursorShapeState {
    desired: CursorRole,
    applied: Option<CursorRole>,
    enter_serial: Option<u32>,
}

impl CursorShapeState {
    fn enter(&mut self, serial: u32) {
        self.enter_serial = Some(serial);
        // Another client can change the compositor cursor before this enter.
        self.applied = None;
    }

    fn reset(&mut self) {
        self.desired = CursorRole::Default;
        self.applied = None;
        self.enter_serial = None;
    }

    fn request(&mut self, role: CursorRole) -> Option<(u32, CursorRole)> {
        self.desired = role;
        if self.applied == Some(role) {
            return None;
        }
        let serial = self.enter_serial?;
        self.applied = Some(role);
        Some((serial, role))
    }
}

fn cursor_shape_for(role: CursorRole) -> wp_cursor_shape_device_v1::Shape {
    use wp_cursor_shape_device_v1::Shape;
    match role {
        CursorRole::Default => Shape::Default,
        CursorRole::Pointer => Shape::Pointer,
        CursorRole::Text => Shape::Text,
        CursorRole::EwResize => Shape::EwResize,
        CursorRole::NsResize => Shape::NsResize,
        CursorRole::Grab => Shape::Grab,
        CursorRole::Grabbing => Shape::Grabbing,
    }
}

struct DragSourceData {
    window: WindowId,
    uri_list: Vec<u8>,
    gnome: Vec<u8>,
    text: Option<Vec<u8>>,
}

impl DragSourceData {
    fn payload_for(&self, mime_type: &str) -> Vec<u8> {
        if mime_type == GNOME_COPIED_FILES_MIME {
            self.gnome.clone()
        } else if mime_type == TEXT_PLAIN_UTF8_MIME {
            self.text.clone().unwrap_or_default()
        } else {
            self.uri_list.clone()
        }
    }
}

struct DragIconState {
    surface: wl_surface::WlSurface,
    slot: ShmSlot,
}

impl DragIconState {
    fn commit_buffer(&self) {
        let width = self.slot.geometry.width as i32;
        let height = self.slot.geometry.height as i32;
        self.surface.set_buffer_scale(1);
        self.surface.attach(Some(&self.slot.buffer), 0, 0);
        self.surface.damage(0, 0, width, height);
        self.surface.commit();
    }
}

struct ActiveDragSource {
    source: wl_data_source::WlDataSource,
    icon: Option<DragIconState>,
    action: DragAction,
    dropped: bool,
}

struct DndOfferState {
    offer: wl_data_offer::WlDataOffer,
    mimes: Vec<String>,
    window: Option<WindowId>,
    x: f64,
    y: f64,
    serial: u32,
    action: DragAction,
    action_received: bool,
    source_actions: wl_data_device_manager::DndAction,
    source_actions_received: bool,
    accepted: bool,
}

impl DndOfferState {
    fn new(offer: wl_data_offer::WlDataOffer) -> Self {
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
    cursor_shape_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor_shape_device: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    cursor_shape: CursorShapeState,
    session_lock: Option<ext_session_lock_v1::ExtSessionLockV1>,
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
        if let Some(lock) = self.session_lock.take() {
            lock.unlock_and_destroy();
        }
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
        cursor_shape_manager,
        cursor_shape_device: None,
        cursor_shape: CursorShapeState::default(),
        session_lock: None,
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
            let lock_surface = lock.get_lock_surface(&surface, &output, qh, id);
            window.lock_surface = Some(lock_surface);
            window.lock_output = Some(output_id);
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
    if !layer_update_in_place(old_layer, new_layer) {
        return Ok(false);
    }
    let Some(layer_surface) = window.layer_surface.clone() else {
        return Ok(false);
    };
    let margins_changed = old_layer.margins != new_layer.margins;
    let size_changed = old_layer.width != new_layer.width || old_layer.height != new_layer.height;
    let pending_before = window.size_pending;
    let has_buffer = window.current_buffer().is_some();
    let defer_margins = defer_layer_margins(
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
        let (width, height) = new_layer.wire_size();
        let old_width = window.width;
        let old_height = window.height;
        layer_surface.set_size(width, height);
        window.size_pending = true;
        // Keep the old buffer and old margin for the resize commit so the
        // anchored screen content stays put; the new-size present applies the
        // pending margin, regions and buffer atomically after configure.
        if window.configured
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

/// wl_shm pools need a read-write descriptor so the compositor can map them.
#[cfg(test)]
fn create_shm_file(path: &Path, bytes: &[u8]) -> Result<File, HostError> {
    use std::io::Write;

    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    Ok(file)
}

fn open_shm_file(path: &Path) -> Result<File, HostError> {
    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?)
}

fn frame_signature(width: u32, height: u32, bytes: &[u8]) -> FrameSignature {
    // Word-wise fold; FNV per byte is slower than the shm copy it guards
    // against. Width and height remain separate fields of the signature.
    let mut hash = 0xcbf29ce484222325u64;
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let mut word = [0u8; 8];
        word.copy_from_slice(chunk);
        hash ^= u64::from_le_bytes(word);
        hash = hash.wrapping_mul(0x100000001b3);
        hash ^= hash >> 29;
    }
    for byte in chunks.remainder() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51afd7ed558ccd);
    hash ^= hash >> 33;
    FrameSignature {
        width,
        height,
        hash,
    }
}

fn cleanup_slots(window: &mut HostWindow, geometry: SlotGeometry) {
    let old_current = window.current_slot;
    let mut keep = Vec::with_capacity(window.slots.len());
    let mut new_current = None;
    let mut kept_spare = false;
    for (index, mut slot) in window.slots.drain(..).enumerate() {
        if Some(index) == old_current {
            new_current = Some(keep.len());
            slot.current = true;
            keep.push(slot);
            continue;
        }
        if !slot.released.load(Ordering::Acquire) {
            keep.push(slot);
            continue;
        }
        if slot.geometry == geometry && !kept_spare {
            slot.current = false;
            keep.push(slot);
            kept_spare = true;
        } else {
            slot.buffer.destroy();
            let _ = fs::remove_file(&slot.path);
        }
    }
    window.current_slot = new_current;
    window.slots = keep;
}

fn create_slot(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    id: WindowId,
    generation: u64,
    geometry: SlotGeometry,
) -> Result<ShmSlot, HostError> {
    let path = shm_dir.join(format!(
        "shm-{}-{}-{}-{}.buf",
        std::process::id(),
        id.0,
        generation,
        geometry.width
    ));
    fs::create_dir_all(shm_dir)?;
    let file = open_shm_file(&path)?;
    file.set_len(geometry.len as u64)?;
    let mapping = ShmMapping::map(&file, geometry.len)?;
    let released = Arc::new(AtomicBool::new(true));
    let pool = shm.create_pool(file.as_fd(), geometry.len as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        geometry.width as i32,
        geometry.height as i32,
        geometry.stride,
        wl_shm::Format::Argb8888,
        qh,
        Arc::clone(&released),
    );
    pool.destroy();
    Ok(ShmSlot {
        buffer,
        released,
        path,
        _file: file,
        mapping,
        geometry,
        current: false,
    })
}

/// Upload an ARGB32 Cairo surface to a wl_shm buffer and commit it.
pub(crate) fn present(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    id: WindowId,
    surface: &ImageSurface,
) -> Result<(), HostError> {
    let shm = shared.shm.clone().ok_or(HostError::NotConnected)?;
    {
        let window = shared
            .windows
            .get(&id)
            .ok_or(HostError::UnknownWindow(id))?;
        if !window.configured {
            return Err(HostError::NotConfigured(id));
        }
        if window.size_pending {
            return Ok(());
        }
        if !window.visible {
            return Ok(());
        }
    }
    surface.flush();
    let stride = surface.stride();
    let width = surface.width();
    let height = surface.height();
    let geometry = SlotGeometry {
        width: width as u32,
        height: height as u32,
        stride,
        len: (stride as usize).saturating_mul(height as usize),
    };
    let mut signature = None;
    let compositor = shared.compositor.clone();
    let background_effect_manager = shared.background_effect_manager.clone();
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    cleanup_slots(window, geometry);
    let existing = window.slots.iter().position(|slot| {
        !slot.current && slot.released.load(Ordering::Acquire) && slot.geometry == geometry
    });
    let (slot_index, signature) = match existing {
        Some(index) => {
            let mut result = None;
            surface
                .with_data(|data| {
                    result = Some(window.slots[index].mapping.write_signature(
                        data,
                        width as u32,
                        height as u32,
                    ));
                })
                .map_err(|error| HostError::Shm(error.to_string()))?;
            let signature = match result {
                Some(Ok(signature)) => signature,
                Some(Err(error)) => return Err(error),
                None => {
                    return Err(HostError::Shm("surface data unavailable".to_string()));
                }
            };
            if window.last_frame == Some(signature) && window.pending.is_empty() {
                return Ok(());
            }
            (index, signature)
        }
        None => {
            surface
                .with_data(|data| {
                    signature = Some(frame_signature(width as u32, height as u32, data));
                })
                .map_err(|error| HostError::Shm(error.to_string()))?;
            let signature =
                signature.ok_or_else(|| HostError::Shm("surface data unavailable".to_string()))?;
            if window.last_frame == Some(signature) && window.pending.is_empty() {
                return Ok(());
            }
            window.buffer_generation += 1;
            let slot = create_slot(&shm, qh, shm_dir, id, window.buffer_generation, geometry)?;
            window.slots.push(slot);
            let index = window.slots.len() - 1;
            let mut write = None;
            surface
                .with_data(|data| {
                    write = Some(window.slots[index].mapping.write(data));
                })
                .map_err(|error| HostError::Shm(error.to_string()))?;
            match write {
                Some(Ok(())) => {}
                Some(Err(error)) => return Err(error),
                None => return Err(HostError::Shm("surface data unavailable".to_string())),
            }
            (index, signature)
        }
    };
    if let Some(old) = window.current_slot {
        window.slots[old].current = false;
    }
    window.slots[slot_index].current = true;
    window.slots[slot_index]
        .released
        .store(false, Ordering::Release);
    let buffer = window.slots[slot_index].buffer.clone();
    let pending = window.pending.take();
    if let Some(region) = &pending.input_region
        && let Some(compositor) = compositor.as_ref()
    {
        let surface = window.surface.clone();
        apply_input_region(compositor, qh, &surface, region);
    }
    if let Some(region) = &pending.blur_region {
        let surface = window.surface.clone();
        set_blur_region(
            compositor.as_ref(),
            background_effect_manager.as_ref(),
            &mut window.background_effect,
            &surface,
            qh,
            region,
        );
    }
    window.surface.attach(Some(&buffer), 0, 0);
    window.surface.damage(0, 0, width, height);
    if let Some(margins) = pending.margins
        && let Some(layer) = &window.layer_surface
    {
        layer.set_margin(margins.top, margins.right, margins.bottom, margins.left);
    }
    window.surface.commit();
    window.current_slot = Some(slot_index);
    window.last_frame = Some(signature);
    window.size_pending = false;
    Ok(())
}

/// Map or unmap an already created window.
pub(crate) fn set_visible(
    shared: &mut HostShared,
    id: WindowId,
    visible: bool,
) -> Result<(), HostError> {
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    window.visible = visible;
    if window.lock_surface.is_some() {
        if visible && let Some(buffer) = window.current_buffer() {
            window.surface.attach(Some(buffer), 0, 0);
            window.surface.commit();
        }
        return Ok(());
    }
    if visible {
        if let Some(buffer) = window.current_buffer() {
            window.surface.attach(Some(buffer), 0, 0);
        }
        window.surface.commit();
    } else {
        window.surface.attach(None, 0, 0);
        window.surface.commit();
    }
    Ok(())
}

/// Destroy a window and release its buffer file.
pub(crate) fn destroy_window(shared: &mut HostShared, id: WindowId) -> Result<(), HostError> {
    let Some(window) = shared.windows.remove(&id) else {
        return Err(HostError::UnknownWindow(id));
    };
    if let Some(effect) = window.background_effect {
        effect.destroy();
    }
    if let Some(layer) = window.layer_surface {
        layer.destroy();
    }
    if let Some(lock_surface) = window.lock_surface {
        lock_surface.destroy();
    }
    if let Some(toplevel) = window.xdg_toplevel {
        toplevel.destroy();
    }
    if let Some(xdg_surface) = window.xdg_surface {
        xdg_surface.destroy();
    }
    for slot in window.slots {
        slot.buffer.destroy();
        let _ = fs::remove_file(slot.path);
    }
    window.surface.destroy();
    if shared
        .windows
        .values()
        .all(|window| window.lock_surface.is_none())
        && let Some(lock) = shared.session_lock.take()
    {
        lock.unlock_and_destroy();
    }
    Ok(())
}

fn drag_action_from_wl(
    action: wayland_client::WEnum<wl_data_device_manager::DndAction>,
) -> DragAction {
    match action {
        wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Copy) => DragAction::Copy,
        wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Move) => DragAction::Move,
        wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Ask) => DragAction::Ask,
        _ => DragAction::None,
    }
}

fn cleanup_drag_icon(icon: DragIconState) {
    icon.slot.buffer.destroy();
    let _ = fs::remove_file(&icon.slot.path);
    icon.surface.destroy();
}

fn create_drag_icon(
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_drag(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    origin: WindowId,
    serial: u32,
    paths: &[String],
    text: Option<&str>,
    icon: &ImageSurface,
) -> Result<(), HostError> {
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

fn is_modifier_keysym(keysym: u32) -> bool {
    use xkbcommon::xkb::keysyms::{
        KEY_Alt_L, KEY_Alt_R, KEY_Caps_Lock, KEY_Control_L, KEY_Control_R, KEY_Hyper_L,
        KEY_Hyper_R, KEY_ISO_Group_Latch, KEY_ISO_Group_Lock, KEY_ISO_Level2_Latch,
        KEY_ISO_Level3_Latch, KEY_ISO_Level3_Lock, KEY_ISO_Level3_Shift, KEY_ISO_Level5_Latch,
        KEY_ISO_Level5_Lock, KEY_ISO_Level5_Shift, KEY_Meta_L, KEY_Meta_R, KEY_Mode_switch,
        KEY_Num_Lock, KEY_Shift_L, KEY_Shift_Lock, KEY_Shift_R, KEY_Super_L, KEY_Super_R,
    };
    [
        KEY_Shift_L,
        KEY_Shift_R,
        KEY_Control_L,
        KEY_Control_R,
        KEY_Caps_Lock,
        KEY_Shift_Lock,
        KEY_Meta_L,
        KEY_Meta_R,
        KEY_Alt_L,
        KEY_Alt_R,
        KEY_Super_L,
        KEY_Super_R,
        KEY_Hyper_L,
        KEY_Hyper_R,
        KEY_Mode_switch,
        KEY_Num_Lock,
        KEY_ISO_Level2_Latch,
        KEY_ISO_Level3_Shift,
        KEY_ISO_Level3_Latch,
        KEY_ISO_Level3_Lock,
        KEY_ISO_Level5_Shift,
        KEY_ISO_Level5_Latch,
        KEY_ISO_Level5_Lock,
        KEY_ISO_Group_Latch,
        KEY_ISO_Group_Lock,
    ]
    .contains(&keysym)
}

fn key_event_data(keysym: u32, text: String) -> (Option<u32>, Option<String>) {
    if keysym == 0 || is_modifier_keysym(keysym) {
        return (None, None);
    }
    (Some(keysym), (!text.is_empty()).then_some(text))
}

fn xkb_key_event(
    xkb_state: &mut XkbState,
    key: u32,
    pressed: bool,
) -> (Option<u32>, Option<String>) {
    let code = xkb::Keycode::new(key.saturating_add(8));
    let sym = xkb_state.key_get_one_sym(code);
    let text = xkb_state.key_get_utf8(code);
    let direction = if pressed {
        KeyDirection::Down
    } else {
        KeyDirection::Up
    };
    xkb_state.update_key(code, direction);
    key_event_data(u32::from(sym), text)
}

fn keyboard_modifiers(state: &XkbState) -> KeyModifiers {
    let effective = xkb::STATE_MODS_EFFECTIVE;
    KeyModifiers {
        shift: state.mod_name_is_active(xkb::MOD_NAME_SHIFT, effective),
        ctrl: state.mod_name_is_active(xkb::MOD_NAME_CTRL, effective),
        alt: state.mod_name_is_active(xkb::MOD_NAME_ALT, effective),
        super_key: state.mod_name_is_active(xkb::MOD_NAME_LOGO, effective),
        caps_lock: state.mod_name_is_active(xkb::MOD_NAME_CAPS, effective),
        num_lock: state.mod_name_is_active(xkb::MOD_NAME_NUM, effective),
    }
}

fn modifier_masks(depressed: u32, latched: u32, locked: u32) -> KeyModifiers {
    let mask = depressed | latched | locked;
    KeyModifiers {
        shift: mask & 0x01 != 0,
        caps_lock: mask & 0x02 != 0,
        ctrl: mask & 0x04 != 0,
        alt: mask & 0x08 != 0,
        num_lock: mask & 0x10 != 0,
        super_key: mask & 0x40 != 0,
    }
}

fn read_keymap_bytes(mut file: File, size: u32) -> std::io::Result<Vec<u8>> {
    // The compositor leaves the keymap fd offset at EOF, so rewind before read.
    file.seek(SeekFrom::Start(0))?;
    let limit = if size == 0 { u64::MAX } else { u64::from(size) };
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn update_keymap(shared: &mut HostShared, format: u32, fd: std::os::fd::OwnedFd, size: u32) {
    if format != 1 {
        return;
    }
    let Ok(bytes) = read_keymap_bytes(File::from(fd), size) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_end_matches('\0');
    let context = shared
        .xkb_context
        .get_or_insert_with(|| XkbContext::new(xkb::CONTEXT_NO_FLAGS));
    if let Some(keymap) = Keymap::new_from_string(
        context,
        text.to_string(),
        KEYMAP_FORMAT_TEXT_V1,
        KEYMAP_COMPILE_NO_FLAGS,
    ) {
        shared.xkb_state = Some(XkbState::new(&keymap));
        shared.key_repeat.focus_lost();
    }
}

pub(crate) fn has_active_key_repeat(shared: &HostShared) -> bool {
    shared.key_repeat.active.is_some()
}

pub(crate) fn key_repeat_wait(shared: &HostShared, now: Instant) -> Option<Duration> {
    shared
        .key_repeat
        .next_due()
        .map(|due| due.saturating_duration_since(now))
}

pub(crate) fn emit_due_key_repeats(
    events: &mut Vec<RuntimeEvent>,
    shared: &mut HostShared,
    now: Instant,
) {
    if shared.key_repeat.active_window() != shared.keyboard_focus {
        shared.key_repeat.focus_lost();
        return;
    }
    let modifiers = shared.modifiers;
    for repeat in shared.key_repeat.take_due(now) {
        events.push(RuntimeEvent::Window(WindowEvent::Key {
            window: repeat.window,
            keycode: repeat.keycode,
            keysym: repeat.keysym,
            utf8: repeat.utf8,
            pressed: true,
            modifiers,
        }));
    }
}

#[cfg(test)]
pub(crate) fn arm_test_repeat(
    shared: &mut HostShared,
    window: WindowId,
    keycode: u32,
    keysym: u32,
    rate: i32,
    delay: i32,
    now: Instant,
) {
    shared.keyboard_focus = Some(window);
    shared.key_repeat.set_info(rate, delay, now);
    shared
        .key_repeat
        .press(window, keycode, Some(keysym), None, now);
}

fn emit_pointer(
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

fn emit_touch(state: &mut LoopData, window: WindowId, phase: TouchPhase, id: i32, x: f64, y: f64) {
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
            } => {
                let window = {
                    let mut host = state.host.borrow_mut();
                    let window = surface_window(&host, &surface);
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
            wl_pointer::Event::Leave { surface, .. } => {
                let (focused, position) = {
                    let mut host = state.host.borrow_mut();
                    let focused =
                        surface_window(&host, &surface).or_else(|| host.pointer_focus.take());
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
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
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
            wl_pointer::Event::Button {
                serial,
                button,
                state: button_state,
                ..
            } => {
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
            wl_pointer::Event::Axis {
                time, axis, value, ..
            } => {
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
            wl_pointer::Event::AxisSource { axis_source } => {
                let mut host = state.host.borrow_mut();
                host.axis_source = match axis_source {
                    wayland_client::WEnum::Value(wl_pointer::AxisSource::Wheel) => {
                        AxisSource::Wheel
                    }
                    wayland_client::WEnum::Value(wl_pointer::AxisSource::Finger) => {
                        AxisSource::Finger
                    }
                    wayland_client::WEnum::Value(wl_pointer::AxisSource::Continuous) => {
                        AxisSource::Continuous
                    }
                    _ => AxisSource::Unknown,
                };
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
            wl_pointer::Event::Frame => {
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
            _ => {}
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_file_is_readable_by_the_compositor() {
        use std::io::{Seek, SeekFrom};
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("v2-shm-test-{}-{}.buf", std::process::id(), serial));
        let bytes = vec![0x5au8; 16 * 4 * 4];
        let mut file = create_shm_file(&path, &bytes).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut readback = Vec::new();
        file.read_to_end(&mut readback).unwrap();
        assert_eq!(readback, bytes);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn shm_mapping_writes_shared_file_bytes() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "v2-shm-map-test-{}-{}.buf",
            std::process::id(),
            serial
        ));
        let bytes = vec![0x33u8; 32 * 4 * 8];
        let file = open_shm_file(&path).unwrap();
        file.set_len(bytes.len() as u64).unwrap();
        let mut mapping = ShmMapping::map(&file, bytes.len()).unwrap();
        let mut frame = vec![0u8; bytes.len()];
        frame[..bytes.len()].copy_from_slice(&bytes);
        mapping.write(&frame).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        drop(mapping);
        drop(file);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn shm_write_signature_matches_hash_and_writes_bytes() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "v2-shm-sig-test-{}-{}.buf",
            std::process::id(),
            serial
        ));
        let mut frame = Vec::with_capacity(32 * 4 * 8 + 5);
        for index in 0..(32 * 4 * 8 + 5) {
            frame.push((index as u8).wrapping_mul(29).wrapping_add(7));
        }
        let file = open_shm_file(&path).unwrap();
        file.set_len(frame.len() as u64).unwrap();
        let mut mapping = ShmMapping::map(&file, frame.len()).unwrap();
        let fused = mapping.write_signature(&frame, 32, 4).unwrap();
        assert_eq!(fused, frame_signature(32, 4, &frame));
        assert_eq!(fs::read(&path).unwrap(), frame);
        drop(mapping);
        drop(file);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn frame_signature_tracks_content_and_dimensions() {
        let frame = vec![0x11u8; 64 * 4 * 4];
        let mut changed = frame.clone();
        changed[17] = 0x22;
        let base = frame_signature(64, 4, &frame);
        assert_eq!(base, frame_signature(64, 4, &frame));
        assert_ne!(base.hash, frame_signature(64, 4, &changed).hash);
        assert_ne!(base, frame_signature(65, 4, &frame));
        assert_ne!(
            frame_signature(1, 1, &[1, 2, 3, 4, 5, 6, 7]).hash,
            frame_signature(1, 1, &[1, 2, 3, 4, 5, 6, 8]).hash
        );
    }

    #[test]
    fn xdg_configure_uses_compositor_size_after_initial_pin() {
        let rules = tinshell_window::WindowSizeRules::pinned(250, 250);
        assert_eq!(resolve_xdg_size(&rules, None, (0, 0)), (250, 250));
        assert_eq!(resolve_xdg_size(&rules, Some((0, 0)), (0, 0)), (250, 250));
        assert_eq!(
            resolve_xdg_size(&rules, Some((640, 480)), (250, 250)),
            (640, 480)
        );
        assert_eq!(
            resolve_xdg_size(&rules, Some((320, 180)), (640, 480)),
            (320, 180)
        );
    }

    #[test]
    fn host_error_display_names_missing_window() {
        let error = HostError::UnknownWindow(WindowId(7));
        assert!(error.to_string().contains("7"));
    }

    #[test]
    fn batched_axis_frames_preserve_protocol_spacing_and_reset_on_gaps() {
        let mut host = HostShared::default();
        assert_eq!(host.map_axis_timestamp(10_000, 5_000), 5_000);
        assert_eq!(host.map_axis_timestamp(10_008, 5_000), 5_008);
        assert_eq!(host.map_axis_timestamp(10_016, 5_000), 5_016);
        assert_eq!(
            host.map_axis_timestamp(10_016, 5_100),
            5_100,
            "frozen protocol time falls back to the runtime clock"
        );
        host.axis_clock_anchor = None;
        host.axis_last_mapped_ms = None;
        assert_eq!(host.map_axis_timestamp(20_000, 9_000), 9_000);
        assert_eq!(host.map_axis_timestamp(30_000, 12_000), 12_000);
        host.reset_axis_frame();
        assert_eq!(host.axis_source, AxisSource::Unknown);
        assert!(host.axis_clock_anchor.is_none());
        assert!(host.axis_last_mapped_ms.is_none());
    }

    #[test]
    fn axis_frames_emit_incremental_touchpad_deltas_then_split_stop() {
        let mut host = HostShared::default();
        host.axis_source = AxisSource::Finger;
        for index in 0..5u64 {
            host.axis_time_ms = Some(1_000 + index as u32 * 16);
            host.axis_pending_y = 2.5;
            host.axis_has_pending = true;
            let (first, second) = host.take_axis_frame(5_000);
            assert!(second.is_none());
            match first {
                Some(PointerKind::ScrollAxis {
                    dx,
                    dy,
                    source,
                    stop,
                    timestamp_ms,
                }) => {
                    assert_eq!(
                        (dx, dy, source, stop),
                        (0.0, 2.5, AxisSource::Finger, false)
                    );
                    assert_eq!(timestamp_ms, 5_000 + index * 16);
                }
                other => panic!("expected touchpad motion, got {other:?}"),
            }
        }
        host.axis_time_ms = Some(1_080);
        host.axis_pending_y = 1.25;
        host.axis_has_pending = true;
        host.axis_stop_pending = true;
        let (motion, stop) = host.take_axis_frame(5_000);
        assert!(matches!(
            motion,
            Some(PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: AxisSource::Finger,
                stop: false,
                timestamp_ms: 5_080,
            }) if (dy - 1.25).abs() < 1e-9
        ));
        assert!(matches!(
            stop,
            Some(PointerKind::ScrollAxis {
                dx: 0.0,
                dy: 0.0,
                source: AxisSource::Finger,
                stop: true,
                timestamp_ms: 5_080,
            })
        ));
        assert_eq!(host.axis_source, AxisSource::Unknown);
        assert!(host.take_axis_frame(5_010) == (None, None));
    }

    #[test]
    fn set_buffer_scale_rejects_unknown_window() {
        let mut shared = HostShared::default();
        let error = set_buffer_scale(&mut shared, WindowId(3), 2).unwrap_err();
        assert!(matches!(error, HostError::UnknownWindow(WindowId(3))));
    }

    #[test]
    fn xdg_title_change_updates_in_place_and_other_fields_recreate() {
        let rules = tinshell_window::WindowSizeRules::pinned(250, 250);
        let old = WindowSpec::xdg("app.test", "abcdefgh", rules);
        let title = WindowSpec::xdg("app.test", "abcdefghi", rules);
        assert_eq!(
            xdg_update_plan(&old, &title),
            Some(Some("abcdefghi".to_string()))
        );
        assert_eq!(xdg_update_plan(&old, &old), Some(None));
        let resized = WindowSpec::xdg(
            "app.test",
            "abcdefgh",
            tinshell_window::WindowSizeRules::pinned(251, 250),
        );
        assert_eq!(xdg_update_plan(&old, &resized), None);
        let renamed = WindowSpec::xdg("app.other", "abcdefgh", rules);
        assert_eq!(xdg_update_plan(&old, &renamed), None);
    }

    #[test]
    fn pending_layer_changes_stage_regions_and_margins_atomically() {
        let mut input = InputRegion::new();
        input.add(tinshell_window::RectI::new(0, 0, 30, 80));
        let mut blur = InputRegion::new();
        blur.add(tinshell_window::RectI::new(2, 2, 20, 60));
        let mut pending = PendingLayerChanges::default();
        assert!(pending.is_empty());
        pending.margins = Some(tinshell_window::Margins::all(4));
        pending.input_region = Some(input.clone());
        pending.blur_region = Some(blur.clone());
        assert!(!pending.is_empty());
        let taken = pending.take();
        assert!(pending.is_empty());
        assert_eq!(taken.margins, Some(tinshell_window::Margins::all(4)));
        assert_eq!(taken.input_region, Some(input));
        assert_eq!(taken.blur_region, Some(blur));
        pending.input_region = Some(InputRegion::new());
        assert_eq!(pending.take().input_region, Some(InputRegion::new()));
    }

    #[test]
    fn layer_regions_defer_while_size_change_is_pending() {
        assert!(defer_layer_regions(true, false));
        assert!(defer_layer_regions(false, true));
        assert!(!defer_layer_regions(false, false));
        assert!(defer_layer_margins(true, true, false, true, true));
        assert!(defer_layer_margins(true, false, true, true, true));
        assert!(!defer_layer_margins(false, true, false, true, true));
        assert!(!defer_layer_margins(true, false, false, true, true));
    }

    #[test]
    fn layer_update_in_place_accepts_margin_size_and_keyboard_changes() {
        let mut old =
            tinshell_window::LayerSurfaceSpec::new("dock-pill", tinshell_window::Layer::Overlay)
                .anchors(tinshell_window::Anchors::TOP)
                .size(
                    tinshell_window::SurfaceDimension::Px(34),
                    tinshell_window::SurfaceDimension::Px(140),
                );
        old.margins = tinshell_window::Margins::all(8);
        let mut moved = old.clone();
        moved.margins = tinshell_window::Margins {
            top: 40,
            ..tinshell_window::Margins::all(8)
        };
        assert!(layer_update_in_place(&old, &moved));
        let mut resized = moved.clone();
        resized.width = tinshell_window::SurfaceDimension::Px(68);
        resized.height = tinshell_window::SurfaceDimension::Px(84);
        resized.keyboard = KeyboardInteractivity::OnDemand;
        assert!(layer_update_in_place(&old, &resized));
        let mut reanchored = moved.clone();
        reanchored.anchors = tinshell_window::Anchors::BOTTOM;
        assert!(!layer_update_in_place(&old, &reanchored));
        let mut relayered = moved.clone();
        relayered.layer = tinshell_window::Layer::Top;
        assert!(!layer_update_in_place(&old, &relayered));
        let mut renamed = moved.clone();
        renamed.namespace = "other".to_string();
        assert!(!layer_update_in_place(&old, &renamed));
        let mut blurred = moved.clone();
        let mut blur = InputRegion::new();
        blur.add(tinshell_window::RectI::new(0, 0, 10, 10));
        blurred.blur_region = blur;
        assert!(layer_update_in_place(&old, &blurred));
    }

    #[test]
    fn fake_keymap_modifier_keys_emit_no_text_while_letters_and_arrows_do() {
        let keymap_text = r#"xkb_keymap {
 xkb_keycodes "test" {
  minimum = 8;
  maximum = 255;
  <LFSH> = 58;
  <LCTL> = 45;
  <LALT> = 72;
  <LWIN> = 141;
  <CAPS> = 66;
  <LEFT> = 113;
  <RIGHT> = 114;
  <AD01> = 24;
 };
 xkb_types "test" {
  virtual_modifiers LevelThree;
  type "ONE_LEVEL" { modifiers = none; level_name[Level1] = "Any"; };
  type "TWO_LEVEL" {
   modifiers = Shift;
   map[Shift] = Level2;
   level_name[Level1] = "Base";
   level_name[Level2] = "Shift";
  };
 };
 xkb_compat "test" { };
 xkb_symbols "test" {
  key <LFSH> { type[Group1] = "ONE_LEVEL", [ Shift_L ] };
  key <LCTL> { type[Group1] = "ONE_LEVEL", [ Control_L ] };
  key <LALT> { type[Group1] = "ONE_LEVEL", [ Alt_L ] };
  key <LWIN> { type[Group1] = "ONE_LEVEL", [ Super_L ] };
  key <CAPS> { type[Group1] = "ONE_LEVEL", [ Caps_Lock ] };
  key <LEFT> { type[Group1] = "ONE_LEVEL", [ Left ] };
  key <RIGHT> { type[Group1] = "ONE_LEVEL", [ Right ] };
  key <AD01> { type[Group1] = "TWO_LEVEL", [ q, Q ] };
  modifier_map Shift { <LFSH> };
  modifier_map Control { <LCTL> };
  modifier_map Mod1 { <LALT> };
  modifier_map Mod4 { <LWIN> };
  modifier_map Lock { <CAPS> };
 };
};"#;
        let context = XkbContext::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = Keymap::new_from_string(
            &context,
            keymap_text.to_string(),
            KEYMAP_FORMAT_TEXT_V1,
            KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("fake keymap compiles");
        let mut state = XkbState::new(&keymap);
        for evdev in [42, 29, 56, 125, 58] {
            let event = xkb_key_event(&mut state, evdev, true);
            assert_eq!(event, (None, None), "modifier evdev {evdev}");
            let release = xkb_key_event(&mut state, evdev, false);
            assert_eq!(release, (None, None), "modifier release evdev {evdev}");
        }
        assert_eq!(xkb_key_event(&mut state, 105, true), (Some(0xff51), None));
        assert_eq!(xkb_key_event(&mut state, 106, true), (Some(0xff53), None));
        assert_eq!(
            xkb_key_event(&mut state, 16, true),
            (Some(u32::from('q')), Some("q".to_string()))
        );
    }

    #[test]
    fn keymap_reader_rewinds_fd_at_eof_and_honors_size() {
        use std::io::Seek;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "v2-keymap-test-{}-{}.xkb",
            std::process::id(),
            serial
        ));
        let bytes = b"xkb_keymap { }\n\0";
        let mut file = create_shm_file(&path, bytes).unwrap();
        let eof = file.stream_position().unwrap();
        assert_eq!(eof, bytes.len() as u64);
        let read = read_keymap_bytes(file, bytes.len() as u32).unwrap();
        assert_eq!(read, bytes);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn cursor_shape_requests_only_change_shapes_with_an_enter_serial() {
        let mut state = CursorShapeState::default();
        assert_eq!(state.request(CursorRole::EwResize), None);
        state.enter(7);
        assert_eq!(
            state.request(CursorRole::EwResize),
            Some((7, CursorRole::EwResize))
        );
        assert_eq!(state.request(CursorRole::EwResize), None);
        state.enter(8);
        assert_eq!(
            state.request(CursorRole::EwResize),
            Some((8, CursorRole::EwResize))
        );
        assert_eq!(state.request(CursorRole::EwResize), None);
        assert_eq!(
            state.request(CursorRole::Default),
            Some((8, CursorRole::Default))
        );
        state.reset();
        assert_eq!(state.enter_serial, None);
        assert_eq!(state.request(CursorRole::Default), None);
        assert_eq!(
            cursor_shape_for(CursorRole::EwResize),
            wp_cursor_shape_device_v1::Shape::EwResize
        );
        assert_eq!(
            cursor_shape_for(CursorRole::Default),
            wp_cursor_shape_device_v1::Shape::Default
        );
        assert_eq!(
            cursor_shape_for(CursorRole::Pointer),
            wp_cursor_shape_device_v1::Shape::Pointer
        );
        assert_eq!(
            cursor_shape_for(CursorRole::Text),
            wp_cursor_shape_device_v1::Shape::Text
        );
        assert_eq!(
            cursor_shape_for(CursorRole::NsResize),
            wp_cursor_shape_device_v1::Shape::NsResize
        );
        assert_eq!(
            cursor_shape_for(CursorRole::Grab),
            wp_cursor_shape_device_v1::Shape::Grab
        );
        assert_eq!(
            cursor_shape_for(CursorRole::Grabbing),
            wp_cursor_shape_device_v1::Shape::Grabbing
        );
    }

    #[test]
    fn cursor_shape_text_role_switches_with_default_on_motion_and_leave() {
        let mut state = CursorShapeState::default();
        state.enter(3);
        assert_eq!(state.request(CursorRole::Text), Some((3, CursorRole::Text)));
        assert_eq!(
            cursor_shape_for(CursorRole::Text),
            wp_cursor_shape_device_v1::Shape::Text
        );
        assert_eq!(state.request(CursorRole::Text), None);
        assert_eq!(
            state.request(CursorRole::Default),
            Some((3, CursorRole::Default))
        );
        state.enter(4);
        assert_eq!(state.request(CursorRole::Text), Some((4, CursorRole::Text)));
        assert_eq!(
            state.request(CursorRole::Default),
            Some((4, CursorRole::Default))
        );
    }

    #[test]
    fn pointer_enter_reapplies_role_after_foreign_text_cursor() {
        struct FakeCursor {
            shape: wp_cursor_shape_device_v1::Shape,
            state: CursorShapeState,
        }

        impl FakeCursor {
            fn new() -> Self {
                Self {
                    shape: wp_cursor_shape_device_v1::Shape::Default,
                    state: CursorShapeState::default(),
                }
            }

            fn apply(&mut self, role: CursorRole) {
                if let Some((_, shape)) = self.state.request(role) {
                    self.shape = cursor_shape_for(shape);
                }
            }
        }

        let mut cursor = FakeCursor::new();
        cursor.state.enter(7);
        cursor.apply(CursorRole::EwResize);
        assert_eq!(cursor.shape, wp_cursor_shape_device_v1::Shape::EwResize);

        cursor.shape = wp_cursor_shape_device_v1::Shape::Text;
        cursor.state.enter(8);
        cursor.apply(CursorRole::Default);
        assert_eq!(cursor.shape, wp_cursor_shape_device_v1::Shape::Default);

        cursor.shape = wp_cursor_shape_device_v1::Shape::Text;
        cursor.state.enter(9);
        cursor.apply(CursorRole::EwResize);
        assert_eq!(cursor.shape, wp_cursor_shape_device_v1::Shape::EwResize);
    }

    #[test]
    fn cursor_shape_motion_updates_role_and_leave_resets_default() {
        let mut state = CursorShapeState::default();
        state.enter(11);
        assert_eq!(
            state.request(CursorRole::EwResize),
            Some((11, CursorRole::EwResize))
        );
        assert_eq!(state.request(CursorRole::EwResize), None);
        assert_eq!(
            state.request(CursorRole::Default),
            Some((11, CursorRole::Default))
        );
        assert_eq!(
            state.request(CursorRole::EwResize),
            Some((11, CursorRole::EwResize))
        );
        assert_eq!(
            state.request(CursorRole::Default),
            Some((11, CursorRole::Default))
        );
        assert_eq!(state.request(CursorRole::Default), None);
    }

    #[test]
    fn host_shared_default_has_no_windows() {
        let shared = HostShared::default();
        assert!(shared.windows.is_empty());
        assert!(outputs(&shared).is_empty());
    }

    #[test]
    fn modifier_masks_map_standard_xkb_bits() {
        let modifiers = modifier_masks(0x05, 0x02, 0x40);
        assert!(modifiers.shift && modifiers.caps_lock && modifiers.ctrl && !modifiers.alt);
        assert!(!modifiers.num_lock && modifiers.super_key);
    }

    #[test]
    fn output_snapshot_is_sorted_by_output_id() {
        let mut shared = HostShared::default();
        shared.output_info.insert(
            OutputId(2),
            OutputInfo {
                id: OutputId(2),
                scale: 2,
                ..OutputInfo::default()
            },
        );
        shared.output_info.insert(
            OutputId(1),
            OutputInfo {
                id: OutputId(1),
                scale: 1,
                ..OutputInfo::default()
            },
        );
        let snapshot = outputs(&shared);
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].id, OutputId(1));
        assert_eq!(snapshot[1].scale, 2);
    }

    fn repeat_state(rate: i32, delay: i32, now: Instant) -> KeyRepeat {
        let mut repeat = KeyRepeat::default();
        repeat.set_info(rate, delay, now);
        repeat
    }

    #[test]
    fn key_repeat_follows_delay_rate_and_stops_on_release() {
        let now = Instant::now();
        let window = WindowId(3);
        let mut repeat = repeat_state(20, 100, now);
        repeat.press(window, 14, Some(0xff08), None, now);
        assert_eq!(repeat.next_due(), Some(now + Duration::from_millis(100)));
        assert!(repeat.take_due(now + Duration::from_millis(99)).is_empty());
        let first = repeat.take_due(now + Duration::from_millis(100));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].keycode, 14);
        assert_eq!(first[0].keysym, Some(0xff08));
        let second = repeat.take_due(now + Duration::from_millis(150));
        assert_eq!(second.len(), 1);
        repeat.release(14);
        assert_eq!(repeat.next_due(), None);
        assert!(repeat.take_due(now + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn key_repeat_ignores_modifier_keys_and_non_repeatable_keys() {
        let now = Instant::now();
        let window = WindowId(4);
        let mut repeat = repeat_state(25, 20, now);
        repeat.press(window, 42, None, None, now);
        assert!(repeat.next_due().is_none());
        repeat.press(window, 28, Some(0xff1b), None, now);
        assert!(repeat.next_due().is_none());
        repeat.press(window, 23, Some(0xff09), None, now);
        assert!(repeat.next_due().is_none());
        repeat.press(window, 23, Some(0xfe20), None, now);
        assert!(repeat.next_due().is_none());
        repeat.press(window, 14, Some(0xff08), None, now);
        assert!(repeat.next_due().is_some());
        repeat.press(window, 42, None, None, now);
        assert!(repeat.next_due().is_none());
        repeat.set_info(0, 20, now);
        repeat.press(window, 14, Some(0xff08), None, now);
        assert!(repeat.next_due().is_none());
    }

    #[test]
    fn key_repeat_emits_repeated_enter_presses() {
        let now = Instant::now();
        let window = WindowId(6);
        let mut repeat = repeat_state(20, 100, now);
        repeat.press(window, 28, Some(0xff0d), Some("\r".into()), now);
        assert_eq!(repeat.next_due(), Some(now + Duration::from_millis(100)));
        let first = repeat.take_due(now + Duration::from_millis(149));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].keysym, Some(0xff0d));
        assert_eq!(first[0].utf8.as_deref(), Some("\r"));
        let second = repeat.take_due(now + Duration::from_millis(151));
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].keysym, Some(0xff0d));
        repeat.release(28);
        assert!(repeat.take_due(now + Duration::from_secs(1)).is_empty());

        let mut keypad = repeat_state(20, 100, now);
        keypad.press(window, 28, Some(0xff8d), None, now);
        assert_eq!(keypad.next_due(), Some(now + Duration::from_millis(100)));
        assert_eq!(keypad.take_due(now + Duration::from_millis(100)).len(), 1);
    }

    #[test]
    fn key_repeat_event_emits_current_modifiers_and_clears_on_focus_loss() {
        let now = Instant::now();
        let window = WindowId(5);
        let mut shared = HostShared::default();
        shared.keyboard_focus = Some(window);
        shared.modifiers.shift = true;
        shared.key_repeat.set_info(10, 10, now);
        shared.key_repeat.press(window, 14, Some(0xff08), None, now);
        let mut events = Vec::new();
        emit_due_key_repeats(&mut events, &mut shared, now + Duration::from_millis(105));
        assert_eq!(events.len(), 1);
        match &events[0] {
            RuntimeEvent::Window(WindowEvent::Key {
                window: w,
                pressed,
                modifiers,
                ..
            }) => {
                assert_eq!(*w, window);
                assert!(*pressed);
                assert!(modifiers.shift);
            }
            other => panic!("unexpected event {other:?}"),
        }
        shared.keyboard_focus = None;
        let mut stopped = Vec::new();
        emit_due_key_repeats(&mut stopped, &mut shared, now + Duration::from_secs(1));
        assert!(stopped.is_empty());
        assert!(shared.key_repeat.next_due().is_none());
    }

    #[test]
    fn drag_source_serves_uri_list_gnome_and_plain_text_payloads() {
        let data = DragSourceData {
            window: WindowId(9),
            uri_list: b"file:///tmp/a\r\n".to_vec(),
            gnome: b"copy\nfile:///tmp/a".to_vec(),
            text: Some(b"selected note text".to_vec()),
        };
        assert_eq!(
            data.payload_for(URI_LIST_MIME),
            b"file:///tmp/a\r\n".to_vec()
        );
        assert_eq!(
            data.payload_for(GNOME_COPIED_FILES_MIME),
            b"copy\nfile:///tmp/a".to_vec()
        );
        assert_eq!(
            data.payload_for(TEXT_PLAIN_UTF8_MIME),
            b"selected note text".to_vec()
        );
        let files_only = DragSourceData { text: None, ..data };
        assert!(files_only.payload_for(TEXT_PLAIN_UTF8_MIME).is_empty());
    }
}
