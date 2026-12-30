use super::*;

const SURFACE_DATA_UNAVAILABLE: &str = "surface data unavailable";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SlotGeometry {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) stride: i32,
    pub(super) len: usize,
}

pub(super) struct ShmSlot {
    pub(super) buffer: wl_buffer::WlBuffer,
    pub(super) released: Arc<AtomicBool>,
    pub(super) path: PathBuf,
    pub(super) _file: File,
    pub(super) mapping: ShmMapping,
    pub(super) geometry: SlotGeometry,
    pub(super) current: bool,
}

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const MAP_SHARED: i32 = 1;

#[allow(unsafe_code)]
// SAFETY: signatures match the POSIX mmap and munmap ABI.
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

pub(super) struct ShmMapping {
    pub(super) ptr: *mut u8,
    pub(super) len: usize,
}

impl ShmMapping {
    #[allow(unsafe_code)]
    pub(super) fn map(file: &File, len: usize) -> Result<Self, HostError> {
        // SAFETY: length covers the shared-memory file and MAP_FAILED is checked below.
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
    pub(super) fn write(&mut self, data: &[u8]) -> Result<(), HostError> {
        if data.len() > self.len {
            return Err(HostError::Shm(format!(
                "frame is {} bytes, slot is {}",
                data.len(),
                self.len
            )));
        }
        // SAFETY: data.len() <= self.len bounds the mapping destination.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr, data.len());
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    pub(super) fn copy_shifted_from(
        &mut self,
        source: &ShmMapping,
        source_geometry: SlotGeometry,
        destination_geometry: SlotGeometry,
        dx: i32,
        dy: i32,
    ) {
        // SAFETY: destination_geometry.len bounds this mapping and all row
        // copies stay within the source and destination slot extents.
        unsafe {
            std::ptr::write_bytes(self.ptr, 0, self.len);
            let source_width = i64::from(source_geometry.width);
            let source_height = i64::from(source_geometry.height);
            let destination_width = i64::from(destination_geometry.width);
            let destination_height = i64::from(destination_geometry.height);
            let start_x = 0i64.max(i64::from(dx));
            let end_x = destination_width.min(source_width + i64::from(dx));
            let start_y = 0i64.max(i64::from(dy));
            let end_y = destination_height.min(source_height + i64::from(dy));
            if end_x <= start_x || end_y <= start_y {
                return;
            }
            let row_bytes = ((end_x - start_x) * 4) as usize;
            let source_x = (start_x - i64::from(dx)) as usize;
            let destination_x = start_x as usize;
            let source_stride = source_geometry.stride as usize;
            let destination_stride = destination_geometry.stride as usize;
            for y in start_y..end_y {
                let source_y = (y - i64::from(dy)) as usize;
                let destination_y = y as usize;
                std::ptr::copy_nonoverlapping(
                    source.ptr.add(source_y * source_stride + source_x * 4),
                    self.ptr
                        .add(destination_y * destination_stride + destination_x * 4),
                    row_bytes,
                );
            }
        }
    }

    #[allow(unsafe_code)]
    pub(super) fn write_signature(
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
            // SAFETY: offset + 8 stays within data.len() <= self.len.
            unsafe {
                std::ptr::copy_nonoverlapping(chunk.as_ptr(), self.ptr.add(offset), 8);
            }
            offset += 8;
            hash ^= u64::from_le_bytes(word);
            hash = hash.wrapping_mul(0x100000001b3);
            hash ^= hash >> 29;
        }
        if !remainder.is_empty() {
            // SAFETY: offset + remainder.len() equals data.len() <= self.len.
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
        // SAFETY: unmaps the exact pointer and length returned by mmap.
        unsafe {
            munmap(self.ptr.cast(), self.len);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FrameSignature {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) hash: u64,
}

/// wl_shm pools need a read-write descriptor so the compositor can map them.
#[cfg(test)]
pub(super) fn create_shm_file(path: &Path, bytes: &[u8]) -> Result<File, HostError> {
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

pub(super) fn open_shm_file(path: &Path) -> Result<File, HostError> {
    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?)
}

pub(super) fn frame_signature(width: u32, height: u32, bytes: &[u8]) -> FrameSignature {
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

pub(super) fn cleanup_slots(window: &mut HostWindow, geometry: SlotGeometry) {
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

pub(super) fn create_slot(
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

/// Build a new-extent preview buffer from the current frame so the compositor
/// never stretches an old frame across a resize commit. The preview commits
/// with the new margins already applied; the next present replaces it.
pub(super) struct ResizePreview {
    pub(super) id: WindowId,
    pub(super) old_size: (u32, u32),
    pub(super) new_size: (u32, u32),
    pub(super) anchors: tinshell_window::Anchors,
    pub(super) old_margins: tinshell_window::Margins,
    pub(super) new_margins: tinshell_window::Margins,
}

pub(super) fn stage_resized_preview(
    window: &mut HostWindow,
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    request: ResizePreview,
) -> Result<bool, HostError> {
    let ResizePreview {
        id,
        old_size,
        new_size,
        anchors,
        old_margins,
        new_margins,
    } = request;
    let Some(old_index) = window.current_slot else {
        return Ok(false);
    };
    let Some(old_slot) = window.slots.get(old_index) else {
        return Ok(false);
    };
    let scale = window.buffer_scale.max(1);
    let width = new_size.0.saturating_mul(scale as u32);
    let height = new_size.1.saturating_mul(scale as u32);
    if width == 0 || height == 0 {
        return Ok(false);
    }
    let geometry = SlotGeometry {
        width,
        height,
        stride: width as i32 * 4,
        len: width as usize * 4 * height as usize,
    };
    let old_geometry = old_slot.geometry;
    let dx_logical = if anchors.contains(tinshell_window::Anchors::LEFT) {
        old_margins.left - new_margins.left
    } else if anchors.contains(tinshell_window::Anchors::RIGHT) {
        new_margins.right + new_size.0 as i32 - old_margins.right - old_size.0 as i32
    } else {
        old_margins.left - new_margins.left
    };
    let dy_logical = if anchors.contains(tinshell_window::Anchors::TOP) {
        old_margins.top - new_margins.top
    } else if anchors.contains(tinshell_window::Anchors::BOTTOM) {
        new_margins.bottom + new_size.1 as i32 - old_margins.bottom - old_size.1 as i32
    } else {
        old_margins.top - new_margins.top
    };
    let dx = dx_logical * scale;
    let dy = dy_logical * scale;
    window.buffer_generation += 1;
    let mut slot = match create_slot(shm, qh, shm_dir, id, window.buffer_generation, geometry) {
        Ok(slot) => slot,
        Err(_) => return Ok(false),
    };
    let Some(source_slot) = window.slots.get(old_index) else {
        slot.buffer.destroy();
        let _ = fs::remove_file(&slot.path);
        return Ok(false);
    };
    slot.mapping
        .copy_shifted_from(&source_slot.mapping, old_geometry, geometry, dx, dy);
    window.slots[old_index].current = false;
    slot.current = true;
    slot.released.store(false, Ordering::Release);
    window.slots.push(slot);
    let index = window.slots.len() - 1;
    window.current_slot = Some(index);
    Ok(true)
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
    let compositor = shared.compositor.clone();
    let background_effect_manager = shared.background_effect_manager.clone();
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    cleanup_slots(window, geometry);
    let Some((slot_index, signature)) =
        prepare_frame_slot(window, surface, &shm, qh, shm_dir, id, geometry)?
    else {
        return Ok(());
    };
    let width = geometry.width as i32;
    let height = geometry.height as i32;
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

fn prepare_frame_slot(
    window: &mut HostWindow,
    surface: &ImageSurface,
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<LoopData>,
    shm_dir: &Path,
    id: WindowId,
    geometry: SlotGeometry,
) -> Result<Option<(usize, FrameSignature)>, HostError> {
    let width = geometry.width;
    let height = geometry.height;
    let existing = window.slots.iter().position(|slot| {
        !slot.current && slot.released.load(Ordering::Acquire) && slot.geometry == geometry
    });
    if let Some(index) = existing {
        let mut result = None;
        surface
            .with_data(|data| {
                result = Some(
                    window.slots[index]
                        .mapping
                        .write_signature(data, width, height),
                );
            })
            .map_err(|error| HostError::Shm(error.to_string()))?;
        let signature = match result {
            Some(Ok(signature)) => signature,
            Some(Err(error)) => return Err(error),
            None => return Err(HostError::Shm(SURFACE_DATA_UNAVAILABLE.to_string())),
        };
        if window.last_frame == Some(signature) && window.pending.is_empty() {
            return Ok(None);
        }
        return Ok(Some((index, signature)));
    }
    let mut signature = None;
    surface
        .with_data(|data| {
            signature = Some(frame_signature(width, height, data));
        })
        .map_err(|error| HostError::Shm(error.to_string()))?;
    let Some(signature) = signature else {
        return Err(HostError::Shm(SURFACE_DATA_UNAVAILABLE.to_string()));
    };
    if window.last_frame == Some(signature) && window.pending.is_empty() {
        return Ok(None);
    }
    window.buffer_generation += 1;
    let slot = create_slot(shm, qh, shm_dir, id, window.buffer_generation, geometry)?;
    window.slots.push(slot);
    let index = window.slots.len() - 1;
    let mut write = None;
    surface
        .with_data(|data| {
            write = Some(window.slots[index].mapping.write(data));
        })
        .map_err(|error| HostError::Shm(error.to_string()))?;
    match write {
        Some(Ok(())) => Ok(Some((index, signature))),
        Some(Err(error)) => Err(error),
        None => Err(HostError::Shm(SURFACE_DATA_UNAVAILABLE.to_string())),
    }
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
    let last_lock_surface = window.lock_surface.is_some()
        && shared
            .windows
            .values()
            .all(|other| other.lock_surface.is_none());
    if last_lock_surface {
        crate::host::release_session_lock(shared);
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resized_preview_shifts_old_pixels_into_the_new_extent() {
        let dir = tinshell_test_support::TempDir::new("preview-shift");
        let source_path = dir.path().join("source.buf");
        let destination_path = dir.path().join("destination.buf");
        let source_geometry = SlotGeometry {
            width: 4,
            height: 3,
            stride: 16,
            len: 48,
        };
        let destination_geometry = SlotGeometry {
            width: 6,
            height: 5,
            stride: 24,
            len: 120,
        };
        let source_file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&source_path)
            .unwrap();
        source_file.set_len(source_geometry.len as u64).unwrap();
        let destination_file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&destination_path)
            .unwrap();
        destination_file
            .set_len(destination_geometry.len as u64)
            .unwrap();
        let mut source = ShmMapping::map(&source_file, source_geometry.len).unwrap();
        let mut destination = ShmMapping::map(&destination_file, destination_geometry.len).unwrap();
        let bytes: Vec<u8> = (0..source_geometry.len as u8).collect();
        source.write(&bytes).unwrap();
        destination.copy_shifted_from(&source, source_geometry, destination_geometry, 2, 1);
        #[allow(unsafe_code)]
        let read = |mapping: &ShmMapping, offset: usize| -> u8 {
            // SAFETY: offsets are bounded by the slot geometry in this test.
            unsafe { *mapping.ptr.add(offset) }
        };
        for y in 0..3usize {
            for x in 0..4usize {
                for channel in 0..4usize {
                    assert_eq!(
                        read(&destination, (y + 1) * 24 + (x + 2) * 4 + channel),
                        read(&source, y * 16 + x * 4 + channel),
                    );
                }
            }
        }
        assert_eq!(read(&destination, 0), 0);
        assert_eq!(read(&destination, 96), 0);
        let _ = dir;
    }
}
