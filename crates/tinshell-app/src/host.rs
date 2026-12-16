//! Layer-shell and XDG window hosting through a Wayland connection.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::io::AsFd;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_window::{InputRegion, KeyboardInteractivity, WindowKind, WindowSpec};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::event::{RuntimeEvent, WindowEvent, WindowId};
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

struct HostWindow {
    surface: wl_surface::WlSurface,
    layer_surface: Option<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    xdg_toplevel: Option<xdg_toplevel::XdgToplevel>,
    spec: WindowSpec,
    width: u32,
    height: u32,
    buffer_scale: i32,
    configured: bool,
    visible: bool,
    buffer: Option<wl_buffer::WlBuffer>,
    shm_file: Option<File>,
    shm_path: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct HostShared {
    pub(crate) compositor: Option<wl_compositor::WlCompositor>,
    pub(crate) shm: Option<wl_shm::WlShm>,
    pub(crate) layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    pub(crate) wm_base: Option<xdg_wm_base::XdgWmBase>,
    windows: HashMap<WindowId, HostWindow>,
    next_id: u32,
}

impl Drop for HostShared {
    fn drop(&mut self) {
        let paths: Vec<PathBuf> = self
            .windows
            .values()
            .filter_map(|window| window.shm_path.clone())
            .collect();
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
    Ok((
        qh,
        HostShared {
            compositor: Some(compositor),
            shm: Some(shm),
            layer_shell: Some(layer_shell),
            wm_base: Some(wm_base),
            windows: HashMap::new(),
            next_id: 0,
        },
        queue,
    ))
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

/// Create a layer or XDG window and request its first configure.
pub(crate) fn create_window(
    shared: &mut HostShared,
    qh: &QueueHandle<LoopData>,
    spec: WindowSpec,
    scale: i32,
) -> Result<WindowId, HostError> {
    let compositor = shared.compositor.clone().ok_or(HostError::NotConnected)?;
    let surface = compositor.create_surface(qh, ());
    shared.next_id += 1;
    let id = WindowId(shared.next_id);
    let mut window = HostWindow {
        surface: surface.clone(),
        layer_surface: None,
        xdg_surface: None,
        xdg_toplevel: None,
        width: 0,
        height: 0,
        buffer_scale: scale.max(1),
        configured: false,
        visible: true,
        buffer: None,
        shm_file: None,
        shm_path: None,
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
            return Err(HostError::UnsupportedRole("session-lock".to_string()));
        }
        WindowKind::InputPanel { .. } => {
            return Err(HostError::UnsupportedRole("input-panel".to_string()));
        }
    }
    shared.windows.insert(id, window);
    surface.commit();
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
    let surface = shared
        .windows
        .get(&id)
        .ok_or(HostError::UnknownWindow(id))?
        .surface
        .clone();
    let wl_region = compositor.create_region(qh, ());
    for rect in region.rects() {
        wl_region.add(rect.x, rect.y, rect.width, rect.height);
    }
    surface.set_input_region(Some(&wl_region));
    wl_region.destroy();
    Ok(())
}

/// Change a window's layer-shell keyboard mode after map.
pub(crate) fn set_keyboard_mode(
    shared: &mut HostShared,
    id: WindowId,
    mode: KeyboardInteractivity,
) -> Result<(), HostError> {
    let layer = shared
        .windows
        .get(&id)
        .ok_or(HostError::UnknownWindow(id))?
        .layer_surface
        .clone()
        .ok_or_else(|| HostError::Protocol(format!("window {id:?} is not a layer window")))?;
    layer.set_keyboard_interactivity(mode.to_wlr());
    Ok(())
}

fn surface_bytes(surface: &ImageSurface) -> Result<(Vec<u8>, i32), HostError> {
    surface.flush();
    let stride = surface.stride();
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(data))
        .map_err(|error| HostError::Shm(error.to_string()))?;
    Ok((bytes, stride))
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
    let compositor = shared.compositor.clone().ok_or(HostError::NotConnected)?;
    let (bytes, stride) = surface_bytes(surface)?;
    fs::create_dir_all(shm_dir)?;
    let window = shared
        .windows
        .get_mut(&id)
        .ok_or(HostError::UnknownWindow(id))?;
    if !window.configured {
        return Err(HostError::NotConfigured(id));
    }
    if !window.visible {
        return Ok(());
    }
    let path = shm_dir.join(format!(
        "shm-{}-{}-{}.buf",
        std::process::id(),
        id.0,
        surface.width()
    ));
    let mut file = File::create(&path)?;
    file.write_all(&bytes)?;
    file.flush()?;
    let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        surface.width(),
        surface.height(),
        stride,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();
    if let Some(old_path) = window.shm_path.replace(path) {
        let _ = fs::remove_file(old_path);
    }
    if let Some(old_buffer) = window.buffer.replace(buffer.clone()) {
        old_buffer.destroy();
    }
    window.shm_file = Some(file);
    window.surface.attach(Some(&buffer), 0, 0);
    window
        .surface
        .damage(0, 0, surface.width(), surface.height());
    window.surface.commit();
    let _ = compositor;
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
    if visible {
        if let Some(buffer) = &window.buffer {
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
    if let Some(layer) = window.layer_surface {
        layer.destroy();
    }
    if let Some(toplevel) = window.xdg_toplevel {
        toplevel.destroy();
    }
    if let Some(xdg_surface) = window.xdg_surface {
        xdg_surface.destroy();
    }
    if let Some(buffer) = window.buffer {
        buffer.destroy();
    }
    window.surface.destroy();
    if let Some(path) = window.shm_path {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for LoopData {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(LoopData: ignore wl_compositor::WlCompositor);
delegate_noop!(LoopData: ignore wl_surface::WlSurface);
delegate_noop!(LoopData: ignore wl_shm::WlShm);
delegate_noop!(LoopData: ignore wl_shm_pool::WlShmPool);
delegate_noop!(LoopData: ignore wl_buffer::WlBuffer);
delegate_noop!(LoopData: ignore wl_region::WlRegion);
delegate_noop!(LoopData: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);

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
                        if resolved_width == 0 {
                            resolved_width = match spec.width {
                                tinshell_window::SurfaceDimension::Px(value) => value,
                                tinshell_window::SurfaceDimension::Auto => window.width,
                            };
                        }
                        if resolved_height == 0 {
                            resolved_height = match spec.height {
                                tinshell_window::SurfaceDimension::Px(value) => value,
                                tinshell_window::SurfaceDimension::Auto => window.height,
                            };
                        }
                    }
                    window.width = resolved_width;
                    window.height = resolved_height;
                    window.configured = true;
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
                    WindowKind::Xdg { size, .. } => size.resolve(
                        (window.width > 0).then_some(window.width),
                        (window.height > 0).then_some(window.height),
                    ),
                    _ => (window.width, window.height),
                };
                window.width = width;
                window.height = height;
                window.configured = true;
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
        if let xdg_toplevel::Event::Close = event {
            state
                .events
                .borrow_mut()
                .push(RuntimeEvent::Window(WindowEvent::Close(*id)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_error_display_names_missing_window() {
        let error = HostError::UnknownWindow(WindowId(7));
        assert!(error.to_string().contains("7"));
    }

    #[test]
    fn host_shared_default_has_no_windows() {
        let shared = HostShared::default();
        assert!(shared.windows.is_empty());
    }
}
