//! Wayland host for the slice dock pill, dock menu and card window.
//!
//! The host connects to the compositor named by `WAYLAND_DISPLAY`, binds
//! layer-shell and xdg-shell, uploads rendered Cairo buffers through wl_shm
//! and maps all three windows. It is structured for an isolated live run; the
//! deterministic PNG render paths do not open a connection.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::io::AsFd;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_theme::Theme;
use tinshell_window::{LayerNamespace, WindowKind};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::card::{CardState, card_window_spec};
use crate::config::SliceConfig;
use crate::dock::{DockGeometry, DockState, dock_surface_spec};
use crate::entry::SliceEntry;
use crate::menu::{MenuState, menu_surface_spec};

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("wayland connect failed: {0}")]
    Connect(String),
    #[error("wayland global missing: {0}")]
    Global(String),
    #[error("wayland dispatch failed: {0}")]
    Dispatch(String),
    #[error("shm buffer failed: {0}")]
    Shm(String),
    #[error("host io failed: {0}")]
    Io(#[from] std::io::Error),
}

struct WindowSlot {
    surface: wl_surface::WlSurface,
    buffer: Option<wl_buffer::WlBuffer>,
    width: u32,
    height: u32,
    configured: bool,
}

struct HostState {
    running: bool,
    windows: Vec<WindowSlot>,
    shm_files: Vec<File>,
    shm_paths: Vec<PathBuf>,
    buffer_generation: u64,
}

impl HostState {
    fn new() -> Self {
        Self {
            running: true,
            windows: Vec::new(),
            shm_files: Vec::new(),
            shm_paths: Vec::new(),
            buffer_generation: 0,
        }
    }

    fn attach(&mut self, index: usize, width: u32, height: u32) {
        let Some(slot) = self.windows.get_mut(index) else {
            return;
        };
        if width > 0 {
            slot.width = width;
        }
        if height > 0 {
            slot.height = height;
        }
        if let Some(buffer) = &slot.buffer {
            slot.surface.attach(Some(buffer), 0, 0);
            slot.surface
                .damage(0, 0, slot.width as i32, slot.height as i32);
            slot.surface.commit();
        }
        slot.configured = true;
    }
}

impl Drop for HostState {
    fn drop(&mut self) {
        for path in &self.shm_paths {
            let _ = fs::remove_file(path);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for HostState {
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

delegate_noop!(HostState: ignore wl_compositor::WlCompositor);
delegate_noop!(HostState: ignore wl_surface::WlSurface);
delegate_noop!(HostState: ignore wl_shm::WlShm);
delegate_noop!(HostState: ignore wl_shm_pool::WlShmPool);
delegate_noop!(HostState: ignore wl_buffer::WlBuffer);
delegate_noop!(HostState: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, usize> for HostState {
    fn event(
        state: &mut Self,
        surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        index: &usize,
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
                state.attach(*index, width, height);
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state.running = false;
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for HostState {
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

impl Dispatch<xdg_surface::XdgSurface, usize> for HostState {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            state.attach(*index, 0, 0);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, usize> for HostState {
    fn event(
        state: &mut Self,
        _toplevel: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            state.running = false;
        }
    }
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

/// wl_shm pools need a read-write descriptor so the compositor can map them.
fn create_shm_file(path: &Path, bytes: &[u8]) -> Result<File, HostError> {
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

fn next_shm_path(state: &mut HostState, runtime_dir: &Path, name: &str) -> PathBuf {
    state.buffer_generation += 1;
    runtime_dir.join(format!(
        "slice-shm-{name}-{}-{}.buf",
        std::process::id(),
        state.buffer_generation
    ))
}

fn create_shm_buffer(
    state: &mut HostState,
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<HostState>,
    runtime_dir: &Path,
    name: &str,
    surface: &ImageSurface,
) -> Result<wl_buffer::WlBuffer, HostError> {
    let (bytes, stride) = surface_bytes(surface)?;
    fs::create_dir_all(runtime_dir)?;
    let path = next_shm_path(state, runtime_dir, name);
    let file = create_shm_file(&path, &bytes)?;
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
    state.shm_files.push(file);
    state.shm_paths.push(path);
    Ok(buffer)
}

fn push_slot(
    state: &mut HostState,
    surface: wl_surface::WlSurface,
    buffer: wl_buffer::WlBuffer,
    width: u32,
    height: u32,
) -> usize {
    let index = state.windows.len();
    state.windows.push(WindowSlot {
        surface,
        buffer: Some(buffer),
        width,
        height,
        configured: false,
    });
    index
}

/// Connect to the compositor and map the slice's dock pill, menu and card.
pub fn run_host(entry: &SliceEntry, config: &SliceConfig) -> Result<(), HostError> {
    let conn =
        Connection::connect_to_env().map_err(|error| HostError::Connect(error.to_string()))?;
    let (globals, mut event_queue) = registry_queue_init::<HostState>(&conn)
        .map_err(|error| HostError::Connect(error.to_string()))?;
    let qh = event_queue.handle();
    let mut state = HostState::new();

    let compositor = globals
        .bind::<wl_compositor::WlCompositor, HostState, ()>(&qh, 1..=6, ())
        .map_err(|error| HostError::Global(format!("wl_compositor: {error}")))?;
    let shm = globals
        .bind::<wl_shm::WlShm, HostState, ()>(&qh, 1..=2, ())
        .map_err(|error| HostError::Global(format!("wl_shm: {error}")))?;
    let layer_shell = globals
        .bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, HostState, ()>(&qh, 3..=4, ())
        .map_err(|error| HostError::Global(format!("zwlr_layer_shell_v1: {error}")))?;
    let wm_base = globals
        .bind::<xdg_wm_base::XdgWmBase, HostState, ()>(&qh, 1..=6, ())
        .map_err(|error| HostError::Global(format!("xdg_wm_base: {error}")))?;

    let theme = Theme::builtin();
    let runtime_dir = entry.paths.runtime_dir.clone();
    let scale = 2.0;

    let dock_state = DockState::sample();
    let dock_geometry = DockGeometry::for_count(config, dock_state.applets.len());
    let dock_image = crate::render::render_dock(config, &dock_state, scale)
        .map_err(|error| HostError::Shm(error.to_string()))?;
    let dock_surface = compositor.create_surface(&qh, ());
    let dock_buffer = create_shm_buffer(&mut state, &shm, &qh, &runtime_dir, "dock", &dock_image)?;
    let dock_index = push_slot(
        &mut state,
        dock_surface.clone(),
        dock_buffer,
        (dock_geometry.width * scale).round() as u32,
        (dock_geometry.height * scale).round() as u32,
    );
    let dock_spec = dock_surface_spec(&entry.identity, config, dock_geometry.width);
    let dock_layer = layer_shell.get_layer_surface(
        &dock_surface,
        None,
        dock_spec.layer.to_wlr(),
        entry.identity.layer_namespace(LayerNamespace::DockPill),
        &qh,
        dock_index,
    );
    apply_layer_spec(&dock_layer, &dock_spec);
    dock_surface.set_buffer_scale(2);
    dock_surface.commit();

    let menu_state = MenuState::sample_wifi(config);
    let menu_image = crate::render::render_menu(config, &menu_state, scale)
        .map_err(|error| HostError::Shm(error.to_string()))?;
    let menu_surface = compositor.create_surface(&qh, ());
    let menu_buffer = create_shm_buffer(&mut state, &shm, &qh, &runtime_dir, "menu", &menu_image)?;
    let menu_index = push_slot(
        &mut state,
        menu_surface.clone(),
        menu_buffer,
        menu_image.width() as u32,
        menu_image.height() as u32,
    );
    let menu_spec = menu_surface_spec(&entry.identity);
    let menu_layer = layer_shell.get_layer_surface(
        &menu_surface,
        None,
        menu_spec.layer.to_wlr(),
        entry.identity.layer_namespace(LayerNamespace::DockMenu),
        &qh,
        menu_index,
    );
    apply_layer_spec(&menu_layer, &menu_spec);
    menu_surface.set_buffer_scale(2);
    menu_surface.commit();

    let card_state = CardState::sample();
    let card_image = crate::render::render_card(config, &card_state, &theme, scale)
        .map_err(|error| HostError::Shm(error.to_string()))?;
    let card_surface = compositor.create_surface(&qh, ());
    let card_buffer = create_shm_buffer(&mut state, &shm, &qh, &runtime_dir, "card", &card_image)?;
    let card_spec = card_window_spec(&entry.identity);
    let (card_app_id, card_title, card_size) = match &card_spec.kind {
        WindowKind::Xdg {
            app_id,
            title,
            size,
        } => (app_id.clone(), title.clone(), size.resolve(None, None)),
        _ => (
            entry.identity.app_id(tinshell_window::WindowAppId::Files),
            "files".to_string(),
            (card_image.width() as u32, card_image.height() as u32),
        ),
    };
    let card_index = push_slot(
        &mut state,
        card_surface.clone(),
        card_buffer,
        card_size.0,
        card_size.1,
    );
    let xdg_surface = wm_base.get_xdg_surface(&card_surface, &qh, card_index);
    let toplevel = xdg_surface.get_toplevel(&qh, card_index);
    toplevel.set_title(card_title);
    toplevel.set_app_id(card_app_id);
    card_surface.set_buffer_scale(2);
    card_surface.commit();

    event_queue
        .roundtrip(&mut state)
        .map_err(|error| HostError::Dispatch(error.to_string()))?;
    while state.running {
        event_queue
            .blocking_dispatch(&mut state)
            .map_err(|error| HostError::Dispatch(error.to_string()))?;
    }
    Ok(())
}

fn apply_layer_spec(
    layer_surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    spec: &tinshell_window::LayerSurfaceSpec,
) {
    layer_surface.set_anchor(spec.anchors.to_wlr());
    layer_surface.set_keyboard_interactivity(spec.keyboard.to_wlr());
    let (width, height) = spec.wire_size();
    layer_surface.set_size(width, height);
    layer_surface.set_exclusive_zone(spec.exclusive_zone);
    layer_surface.set_margin(
        spec.margins.top,
        spec.margins.right,
        spec.margins.bottom,
        spec.margins.left,
    );
}

/// Render one surface into a wl_shm-ready ARGB32 byte buffer without a
/// compositor connection.
pub fn encode_surface(surface: &ImageSurface) -> Result<(Vec<u8>, i32), HostError> {
    surface_bytes(surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryRequest;
    use tinshell_draw::{Canvas, Paint};

    #[test]
    fn shm_files_open_read_write_and_use_unique_generations() {
        use std::io::{Read, Seek, SeekFrom};
        let dir =
            std::env::temp_dir().join(format!("tinshell-slice-shm-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut state = HostState::new();
        let first = next_shm_path(&mut state, &dir, "dock");
        let second = next_shm_path(&mut state, &dir, "dock");
        assert_ne!(first, second);
        let bytes = vec![0x5au8; 16 * 4];
        let mut file = create_shm_file(&first, &bytes).unwrap();
        file.flush().unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut readback = Vec::new();
        file.read_to_end(&mut readback).unwrap();
        assert_eq!(readback, bytes);
        let _ = fs::remove_file(first);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shm_encoding_is_argb32_sized_and_premultiplied() {
        let (surface, cr) = Canvas::new_surface(4, 4).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        surface.flush();
        let (bytes, stride) = encode_surface(&surface).unwrap();
        assert_eq!(stride, 16);
        assert_eq!(bytes.len(), 4 * 16);
        assert!(bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn development_host_uses_isolated_runtime_and_distinct_names() {
        let entry = EntryRequest {
            production: false,
            allow_production: false,
            isolated_dir: Some(PathBuf::from("/tmp/lev-scratch/host-test")),
        }
        .resolve(&tinshell_paths::SystemEnv)
        .unwrap();
        assert!(
            entry
                .paths
                .runtime_dir
                .starts_with("/tmp/lev-scratch/host-test")
        );
        assert_eq!(entry.dock_namespace(), "tinshell-v2-dev-slice-dock-pill");
        assert_eq!(entry.menu_namespace(), "tinshell-v2-dev-slice-dock-menu");
        assert_eq!(entry.card_app_id(), "io.Astal.files.v2dev.slice");
    }

    #[test]
    fn render_buffers_match_shm_upload_size() {
        let config = SliceConfig::default();
        let dock = crate::render::render_dock(&config, &DockState::sample(), 2.0).unwrap();
        let (bytes, stride) = encode_surface(&dock).unwrap();
        assert_eq!(dock.width(), 228);
        assert_eq!(dock.height(), 280);
        assert_eq!(stride, 228 * 4);
        assert_eq!(bytes.len(), 228 * 280 * 4);
    }
}
