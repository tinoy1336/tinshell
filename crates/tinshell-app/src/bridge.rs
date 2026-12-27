//! Window attach bridge between an app and the shared window host.
//!
//! An app declares its live windows as [`WindowBinding`] values. The bridge
//! creates the host windows, forwards window events by key and presents the
//! rendered frames for windows that changed.

use std::collections::BTreeMap;

use cairo::ImageSurface;
use tinshell_window::{
    ContentExtent, CursorRole, InputRegion, KeyboardInteractivity, WindowKind, WindowSpec,
};

use crate::event::{OutputEvent, OutputInfo, WindowEvent, WindowId};

/// One Wayland drag-and-drop request emitted by an app after a row drag
/// crosses its motion threshold.
pub struct DragStartRequest {
    pub serial: u32,
    pub paths: Vec<String>,
    pub text: Option<String>,
    pub icon: ImageSurface,
}
use crate::frame_log;
use crate::host::HostError;
use crate::runtime::Runtime;

/// One app window and the host role it maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowBinding {
    pub key: String,
    pub spec: WindowSpec,
    pub input_region: Option<InputRegion>,
}

impl WindowBinding {
    pub fn new(key: impl Into<String>, spec: WindowSpec) -> Self {
        Self {
            key: key.into(),
            spec,
            input_region: None,
        }
    }

    pub fn input_region(mut self, region: InputRegion) -> Self {
        self.input_region = Some(region);
        self
    }
}

/// Bridge failures.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error(transparent)]
    Host(#[from] HostError),
    #[error("window '{key}' render failed: {message}")]
    Render { key: String, message: String },
}

/// App state driven by the window bridge.
pub trait WindowApplication {
    /// Current live windows with stable keys.
    fn window_bindings(&self) -> Vec<WindowBinding>;

    /// Optional revision of the declared bindings; an unchanged revision lets
    /// the bridge skip rebuilding windows.
    fn window_bindings_revision(&self) -> Option<u64> {
        None
    }

    /// Deliver one host window event for `key`.
    fn window_event(&mut self, key: &str, event: &WindowEvent);

    /// Render one frame for `key` at logical `width` by `height`.
    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String>;

    /// Deliver one compositor output update.
    fn output_event(&mut self, _event: &OutputEvent) {}

    /// Desired content-derived logical extent for window `key`, computed from
    /// layout without reading the current window allocation. Only layer
    /// windows reconcile this extent; XDG card windows keep their size rules.
    fn window_content_extent(&self, _key: &str) -> Option<ContentExtent> {
        None
    }

    /// Monotonic content generation for window `key`. A change marks the
    /// window dirty, forces the next present to commit and reaches
    /// [`WindowApplication::render_window_generation`].
    fn window_content_generation(&self, _key: &str) -> u64 {
        0
    }

    /// Render one frame with the window's content generation. Frame caches key
    /// on logical extent, scale and generation so content changes miss.
    fn render_window_generation(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
        _content_generation: u64,
    ) -> Result<ImageSurface, String> {
        self.render_window(key, width, height, scale)
    }

    /// Pointer cursor role for surface-local `(x, y)` on window `key`.
    fn pointer_cursor(&self, _key: &str, _x: f64, _y: f64) -> CursorRole {
        CursorRole::Default
    }

    /// Take a pending Wayland drag start emitted by the last window event.
    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        None
    }

    /// Called when the presenter could not start the requested Wayland drag,
    /// allowing the app to restore an in-window drag fallback.
    fn drag_start_failed(&mut self) {}
}

/// Host window operations the bridge presents through.
pub trait WindowPresenter {
    fn outputs(&self) -> Vec<OutputInfo> {
        Vec::new()
    }
    fn outputs_revision(&self) -> Option<u64> {
        None
    }
    fn create_window(&mut self, spec: WindowSpec, scale: i32) -> Result<WindowId, HostError>;
    fn set_buffer_scale(&mut self, _window: WindowId, _scale: i32) -> Result<(), HostError> {
        Ok(())
    }
    fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError>;
    fn set_input_region(&mut self, window: WindowId, region: &InputRegion)
    -> Result<(), HostError>;
    fn set_keyboard_mode(
        &mut self,
        window: WindowId,
        mode: KeyboardInteractivity,
    ) -> Result<(), HostError>;
    fn set_visible(&mut self, window: WindowId, visible: bool) -> Result<(), HostError>;
    fn destroy_window(&mut self, window: WindowId) -> Result<(), HostError>;
    /// Update an existing window in place when its role allows it. Returning
    /// false asks the bridge to recreate the window from the new spec.
    fn update_window_spec(
        &mut self,
        _window: WindowId,
        _spec: &WindowSpec,
    ) -> Result<bool, HostError> {
        Ok(false)
    }
    /// Drop the duplicate-frame check so the next present commits a buffer.
    fn force_next_frame(&mut self, _window: WindowId) -> Result<(), HostError> {
        Ok(())
    }
    /// True while a layer resize waits for the compositor configure. The host
    /// keeps the old frame until configure settles; the bridge keeps the
    /// window dirty so the reflow replays once it does.
    fn window_size_pending(&self, _window: WindowId) -> bool {
        false
    }
    /// Request a pointer cursor role for `window`.
    fn set_pointer_cursor(
        &mut self,
        _window: WindowId,
        _role: CursorRole,
    ) -> Result<(), HostError> {
        Ok(())
    }
    /// Start one Wayland drag-and-drop operation from `origin`.
    fn start_drag(
        &mut self,
        _origin: WindowId,
        _serial: u32,
        _paths: &[String],
        _text: Option<&str>,
        _icon: &ImageSurface,
    ) -> Result<(), HostError> {
        Ok(())
    }
}

impl WindowPresenter for Runtime {
    fn outputs(&self) -> Vec<OutputInfo> {
        Runtime::outputs(self)
    }

    fn outputs_revision(&self) -> Option<u64> {
        Some(Runtime::outputs_revision(self))
    }

    fn create_window(&mut self, spec: WindowSpec, scale: i32) -> Result<WindowId, HostError> {
        Runtime::create_window(self, spec, scale)
    }

    fn set_buffer_scale(&mut self, window: WindowId, scale: i32) -> Result<(), HostError> {
        Runtime::set_buffer_scale(self, window, scale)
    }

    fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError> {
        Runtime::present(self, window, surface)
    }

    fn set_input_region(
        &mut self,
        window: WindowId,
        region: &InputRegion,
    ) -> Result<(), HostError> {
        Runtime::set_input_region(self, window, region)
    }

    fn set_keyboard_mode(
        &mut self,
        window: WindowId,
        mode: KeyboardInteractivity,
    ) -> Result<(), HostError> {
        Runtime::set_keyboard_mode(self, window, mode)
    }

    fn set_visible(&mut self, window: WindowId, visible: bool) -> Result<(), HostError> {
        Runtime::set_visible(self, window, visible)
    }

    fn destroy_window(&mut self, window: WindowId) -> Result<(), HostError> {
        Runtime::destroy_window(self, window)
    }

    fn update_window_spec(
        &mut self,
        window: WindowId,
        spec: &WindowSpec,
    ) -> Result<bool, HostError> {
        Runtime::update_window_spec(self, window, spec)
    }

    fn force_next_frame(&mut self, window: WindowId) -> Result<(), HostError> {
        Runtime::force_next_frame(self, window)
    }

    fn window_size_pending(&self, window: WindowId) -> bool {
        Runtime::size_pending(self, window)
    }

    fn start_drag(
        &mut self,
        origin: WindowId,
        serial: u32,
        paths: &[String],
        text: Option<&str>,
        icon: &ImageSurface,
    ) -> Result<(), HostError> {
        Runtime::start_drag(self, origin, serial, paths, text, icon)
    }

    fn set_pointer_cursor(&mut self, window: WindowId, role: CursorRole) -> Result<(), HostError> {
        Runtime::set_pointer_cursor(self, window, role)
    }
}

struct BoundWindow {
    key: String,
    spec: WindowSpec,
    input_region: Option<InputRegion>,
    content_extent: Option<ContentExtent>,
    content_generation: u64,
    width: u32,
    height: u32,
    configured: bool,
    awaiting_resize: bool,
    dirty: bool,
    scale: f64,
    lock_output: Option<crate::event::OutputId>,
}

impl BoundWindow {
    fn configured_size(&self) -> (u32, u32) {
        if self.width > 0 && self.height > 0 {
            (self.width, self.height)
        } else {
            spec_size(&self.spec)
        }
    }
}

#[derive(Clone)]
struct ResolvedBinding {
    binding: WindowBinding,
    content_extent: Option<ContentExtent>,
    content_generation: u64,
}

fn layer_dimensions(spec: &WindowSpec) -> Option<(u32, u32)> {
    match &spec.kind {
        WindowKind::Layer(layer) => Some(layer.wire_size()),
        _ => None,
    }
}

fn resolve_binding<A: WindowApplication + ?Sized>(
    app: &A,
    binding: WindowBinding,
) -> ResolvedBinding {
    let is_layer = matches!(binding.spec.kind, WindowKind::Layer(_));
    let content_extent = is_layer
        .then(|| app.window_content_extent(&binding.key))
        .flatten();
    let content_generation = app.window_content_generation(&binding.key);
    let mut binding = binding;
    if let (Some(extent), WindowKind::Layer(layer)) = (content_extent, &mut binding.spec.kind) {
        extent.apply_to_layer(layer);
    }
    ResolvedBinding {
        binding,
        content_extent,
        content_generation,
    }
}

fn spec_size(spec: &WindowSpec) -> (u32, u32) {
    use tinshell_window::SurfaceDimension;
    match &spec.kind {
        WindowKind::Layer(layer) => {
            let width = match layer.width {
                SurfaceDimension::Px(value) => value,
                SurfaceDimension::Auto => 0,
            };
            let height = match layer.height {
                SurfaceDimension::Px(value) => value,
                SurfaceDimension::Auto => 0,
            };
            (width, height)
        }
        WindowKind::Xdg { size, .. } => size.resolve(None, None),
        WindowKind::SessionLock(_) | WindowKind::InputPanel { .. } => (0, 0),
    }
}

/// Window id carried by a host window event.
pub fn event_window(event: &WindowEvent) -> WindowId {
    match event {
        WindowEvent::Configure { window, .. }
        | WindowEvent::Close(window)
        | WindowEvent::Focus { window, .. }
        | WindowEvent::Pointer { window, .. }
        | WindowEvent::DndEnter { window, .. }
        | WindowEvent::DndMotion { window, .. }
        | WindowEvent::DndLeave { window }
        | WindowEvent::DndDrop { window, .. }
        | WindowEvent::DragSourceFinished { window, .. }
        | WindowEvent::Touch { window, .. }
        | WindowEvent::Key { window, .. } => *window,
    }
}

/// Maximum output scale across `outputs`, or 1.0 when none are reported.
pub fn shared_output_scale(outputs: &[OutputInfo]) -> f64 {
    outputs
        .iter()
        .map(|output| f64::from(output.scale.max(1)))
        .fold(1.0_f64, f64::max)
}

fn output_scale_for(outputs: &[OutputInfo], id: crate::event::OutputId) -> Option<f64> {
    outputs
        .iter()
        .find(|output| output.id == id)
        .map(|output| f64::from(output.scale.max(1)))
}

/// Host window identity used by on-demand frame measurement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: WindowId,
    pub key: String,
    pub label: String,
    pub configured: bool,
}

/// Per-app binding between app window keys and host window ids.
pub struct WindowBridge {
    windows: BTreeMap<WindowId, BoundWindow>,
    keys: BTreeMap<String, WindowId>,
    scale: f64,
    bindings_revision: Option<u64>,
    outputs_revision: Option<u64>,
}

impl Default for WindowBridge {
    fn default() -> Self {
        Self::new(1.0)
    }
}

impl WindowBridge {
    pub fn new(scale: f64) -> Self {
        Self {
            windows: BTreeMap::new(),
            keys: BTreeMap::new(),
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
            bindings_revision: None,
            outputs_revision: None,
        }
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    pub fn set_scale<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
        scale: f64,
    ) -> Result<(), BridgeError> {
        if !(scale.is_finite() && scale > 0.0) || scale == self.scale {
            return Ok(());
        }
        self.scale = scale;
        let ids: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, bound)| bound.lock_output.is_none())
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.apply_window_scale(presenter, id, scale)?;
        }
        Ok(())
    }

    fn apply_window_scale<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
        id: WindowId,
        scale: f64,
    ) -> Result<(), BridgeError> {
        {
            let Some(bound) = self.windows.get_mut(&id) else {
                return Ok(());
            };
            if bound.scale == scale {
                return Ok(());
            }
            bound.scale = scale;
            bound.dirty = true;
        }
        let wire_scale = scale.round().max(1.0) as i32;
        presenter.set_buffer_scale(id, wire_scale)?;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub fn window_id(&self, key: &str) -> Option<WindowId> {
        self.keys.get(key).copied()
    }

    pub fn key_for(&self, window: WindowId) -> Option<&str> {
        self.windows.get(&window).map(|bound| bound.key.as_str())
    }

    pub fn is_configured(&self, window: WindowId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|bound| bound.configured)
    }

    /// Host windows with their stable keys and report labels.
    pub fn window_infos(&self) -> Vec<WindowInfo> {
        self.windows
            .iter()
            .map(|(id, bound)| WindowInfo {
                id: *id,
                key: bound.key.clone(),
                label: frame_log::window_label(&bound.spec),
                configured: bound.configured,
            })
            .collect()
    }

    /// Mark one configured window dirty for the next present.
    pub fn mark_window_dirty(&mut self, window: WindowId) -> bool {
        match self.windows.get_mut(&window) {
            Some(bound) if bound.configured => {
                bound.dirty = true;
                true
            }
            _ => false,
        }
    }

    pub fn mark_all_dirty(&mut self) {
        for window in self.windows.values_mut() {
            window.dirty = true;
        }
    }

    /// True when any configured window needs a new frame.
    pub fn has_dirty(&self) -> bool {
        self.windows
            .values()
            .any(|window| window.configured && window.dirty)
    }

    /// Reconcile the host windows with the app's declared bindings.
    pub fn sync<P: WindowPresenter + ?Sized, A: WindowApplication + ?Sized>(
        &mut self,
        presenter: &mut P,
        app: &A,
    ) -> Result<(), BridgeError> {
        let revision = app.window_bindings_revision();
        let outputs_revision = presenter.outputs_revision();
        let content_changed = self.windows.values().any(|bound| {
            let extent = matches!(bound.spec.kind, WindowKind::Layer(_))
                .then(|| app.window_content_extent(&bound.key))
                .flatten();
            extent != bound.content_extent
                || app.window_content_generation(&bound.key) != bound.content_generation
        });
        if revision.is_some() && self.bindings_revision == revision && !content_changed {
            if self.windows.is_empty() {
                return Ok(());
            }
            if outputs_revision.is_some() && self.outputs_revision == outputs_revision {
                return Ok(());
            }
            let mut outputs = presenter.outputs();
            outputs.sort_by_key(|output| output.id);
            if !outputs.is_empty() {
                self.set_scale(presenter, shared_output_scale(&outputs))?;
            }
            let lock_targets: Vec<(WindowId, f64)> = self
                .windows
                .iter()
                .filter_map(|(id, bound)| {
                    let output_id = bound.lock_output?;
                    let scale = output_scale_for(&outputs, output_id).unwrap_or(self.scale);
                    Some((*id, scale))
                })
                .collect();
            for (id, scale) in lock_targets {
                self.apply_window_scale(presenter, id, scale)?;
            }
            self.outputs_revision = outputs_revision;
            return Ok(());
        }
        let bindings = app.window_bindings();
        self.bindings_revision = revision;
        if self.windows.is_empty() && bindings.is_empty() {
            return Ok(());
        }
        let mut wanted: BTreeMap<String, ResolvedBinding> = BTreeMap::new();
        for binding in bindings {
            let key = binding.key.clone();
            wanted.insert(key, resolve_binding(app, binding));
        }

        let mut stale: Vec<WindowId> = Vec::new();
        let mut updates: Vec<(WindowId, ResolvedBinding)> = Vec::new();
        for (id, bound) in &self.windows {
            match wanted.get(&bound.key) {
                None => stale.push(*id),
                Some(resolved)
                    if resolved.binding.spec != bound.spec
                        || resolved.content_extent != bound.content_extent
                        || resolved.content_generation != bound.content_generation =>
                {
                    updates.push((*id, resolved.clone()));
                }
                Some(_) => {}
            }
        }
        for id in stale {
            self.remove_window(presenter, id)?;
        }
        for (id, resolved) in updates {
            let (size_changed, changed) = match self.windows.get(&id) {
                Some(bound) => (
                    layer_dimensions(&bound.spec) != layer_dimensions(&resolved.binding.spec),
                    resolved.content_extent != bound.content_extent
                        || resolved.content_generation != bound.content_generation,
                ),
                None => continue,
            };
            if presenter.update_window_spec(id, &resolved.binding.spec)? {
                if let Some(bound) = self.windows.get_mut(&id) {
                    bound.spec = resolved.binding.spec;
                    bound.content_extent = resolved.content_extent;
                    bound.content_generation = resolved.content_generation;
                    if size_changed {
                        bound.awaiting_resize = true;
                    }
                    if size_changed || changed {
                        bound.dirty = true;
                        presenter.force_next_frame(id)?;
                    }
                }
            } else {
                self.remove_window(presenter, id)?;
            }
        }

        let mut outputs = presenter.outputs();
        outputs.sort_by_key(|output| output.id);
        if !outputs.is_empty() {
            self.set_scale(presenter, shared_output_scale(&outputs))?;
        }
        let lock_targets: Vec<(WindowId, f64)> = self
            .windows
            .iter()
            .filter_map(|(id, bound)| {
                let output_id = bound.lock_output?;
                let scale = output_scale_for(&outputs, output_id).unwrap_or(self.scale);
                Some((*id, scale))
            })
            .collect();
        for (id, scale) in lock_targets {
            self.apply_window_scale(presenter, id, scale)?;
        }

        let mut bound_lock_outputs: Vec<crate::event::OutputId> = self
            .windows
            .values()
            .filter_map(|bound| bound.lock_output)
            .collect();
        for (key, resolved) in wanted {
            let binding = &resolved.binding;
            if let Some(id) = self.keys.get(&key).copied() {
                let window = self
                    .windows
                    .get_mut(&id)
                    .expect("key index matches window map");
                let region_changed = window.input_region != binding.input_region;
                window.input_region = binding.input_region.clone();
                if region_changed {
                    let empty = InputRegion::new();
                    let region = binding.input_region.as_ref().unwrap_or(&empty);
                    presenter.set_input_region(id, region)?;
                }
                continue;
            }
            let lock_output = if matches!(&binding.spec.kind, WindowKind::SessionLock(_)) {
                let picked = outputs
                    .iter()
                    .map(|output| output.id)
                    .find(|id| !bound_lock_outputs.contains(id))
                    .or_else(|| outputs.last().map(|output| output.id));
                if let Some(id) = picked {
                    bound_lock_outputs.push(id);
                }
                picked
            } else {
                None
            };
            let scale = lock_output
                .and_then(|id| output_scale_for(&outputs, id))
                .unwrap_or(self.scale);
            let wire_scale = scale.round().max(1.0) as i32;
            let id = presenter.create_window(binding.spec.clone(), wire_scale)?;
            if let Some(region) = &binding.input_region {
                presenter.set_input_region(id, region)?;
            }
            let (width, height) = spec_size(&binding.spec);
            self.windows.insert(
                id,
                BoundWindow {
                    key: key.clone(),
                    spec: binding.spec.clone(),
                    input_region: binding.input_region.clone(),
                    content_extent: resolved.content_extent,
                    content_generation: resolved.content_generation,
                    width,
                    height,
                    configured: false,
                    awaiting_resize: false,
                    dirty: true,
                    scale,
                    lock_output,
                },
            );
            self.keys.insert(key, id);
        }
        self.outputs_revision = outputs_revision;
        Ok(())
    }

    fn remove_window<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
        id: WindowId,
    ) -> Result<(), BridgeError> {
        self.windows.remove(&id);
        self.keys.retain(|_, value| *value != id);
        match presenter.destroy_window(id) {
            Ok(()) | Err(HostError::UnknownWindow(_)) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Route one host window event to the owning app window.
    ///
    /// Returns false when the event names a window this bridge does not own.
    pub fn handle_event<P: WindowPresenter + ?Sized, A: WindowApplication + ?Sized>(
        &mut self,
        presenter: &mut P,
        app: &mut A,
        event: &WindowEvent,
    ) -> Result<bool, BridgeError> {
        let id = event_window(event);
        let Some(key) = self.key_for(id).map(str::to_string) else {
            return Ok(false);
        };
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if let Some(window) = self.windows.get_mut(&id) {
                    if *width > 0 {
                        window.width = *width;
                    }
                    if *height > 0 {
                        window.height = *height;
                    }
                    window.configured = true;
                    window.awaiting_resize = false;
                    window.dirty = true;
                }
                app.window_event(&key, event);
                // ack_configure is double-buffered: the next present must
                // commit the current buffer so the new configure applies.
                presenter.force_next_frame(id)?;
                Ok(true)
            }
            WindowEvent::Close(_) => {
                app.window_event(&key, event);
                self.remove_window(presenter, id)?;
                Ok(true)
            }
            _ => {
                app.window_event(&key, event);
                if let Some(request) = app.take_drag_start()
                    && presenter
                        .start_drag(
                            id,
                            request.serial,
                            &request.paths,
                            request.text.as_deref(),
                            &request.icon,
                        )
                        .is_err()
                {
                    app.drag_start_failed();
                }
                if let WindowEvent::Pointer { kind, x, y, .. } = event {
                    let role = if matches!(kind, crate::event::PointerKind::Leave) {
                        CursorRole::Default
                    } else {
                        app.pointer_cursor(&key, *x, *y)
                    };
                    presenter.set_pointer_cursor(id, role)?;
                }
                if let Some(window) = self.windows.get_mut(&id) {
                    window.dirty = true;
                }
                Ok(true)
            }
        }
    }

    /// Present rendered frames for every configured window marked dirty.
    ///
    /// Returns the number of frames presented.
    pub fn present_dirty<P: WindowPresenter + ?Sized, A: WindowApplication + ?Sized>(
        &mut self,
        presenter: &mut P,
        app: &mut A,
    ) -> Result<usize, BridgeError> {
        self.present_dirty_with(presenter, app, |_| {})
    }

    /// Present dirty frames and report every window id that presented.
    pub fn present_dirty_with<P: WindowPresenter + ?Sized, A: WindowApplication + ?Sized>(
        &mut self,
        presenter: &mut P,
        app: &mut A,
        mut on_presented: impl FnMut(WindowId),
    ) -> Result<usize, BridgeError> {
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        let mut presented = 0;
        for id in ids {
            let Some(bound) = self.windows.get(&id) else {
                continue;
            };
            if !bound.configured || !bound.dirty {
                continue;
            }
            if bound.awaiting_resize || presenter.window_size_pending(id) {
                continue;
            }
            let (width, height) = bound.configured_size();
            if width == 0 || height == 0 {
                continue;
            }
            let key = bound.key.clone();
            let scale = bound.scale;
            let content_generation = bound.content_generation;
            let surface = app
                .render_window_generation(&key, width, height, scale, content_generation)
                .map_err(|message| BridgeError::Render { key, message })?;
            presenter.present(id, &surface)?;
            if let Some(window) = self.windows.get_mut(&id) {
                window.dirty = false;
            }
            presented += 1;
            on_presented(id);
        }
        Ok(presented)
    }

    /// Forward one compositor output update to the app.
    pub fn output_event<A: WindowApplication + ?Sized>(
        &mut self,
        app: &mut A,
        event: &OutputEvent,
    ) {
        app.output_event(event);
        self.mark_all_dirty();
    }

    /// Destroy every host window owned by this bridge.
    pub fn destroy_all<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
    ) -> Result<(), BridgeError> {
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            self.remove_window(presenter, id)?;
        }
        self.keys.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{OutputId, PointerKind, RuntimeEvent};
    use crate::runtime::RuntimeError;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tinshell_window::{
        Anchors, Layer, LayerSurfaceSpec, Margins, SessionLockSpec, SurfaceDimension,
        WindowSizeRules,
    };

    struct FakePresenter {
        next: u32,
        created: Vec<WindowSpec>,
        created_scales: Vec<i32>,
        buffer_scales: Vec<(WindowId, i32)>,
        forced: Vec<WindowId>,
        outputs: Vec<OutputInfo>,
        presented: Vec<(WindowId, i32, i32)>,
        destroyed: Vec<WindowId>,
        regions: Vec<(WindowId, InputRegion)>,
        updated: Vec<(WindowId, WindowSpec)>,
        pending_configure: Option<WindowId>,
        layer_sizes: Vec<(WindowId, u32, u32)>,
        accept_updates: bool,
        log: Rc<RefCell<Vec<String>>>,
        outputs_calls: std::cell::Cell<usize>,
        cursors: Vec<(WindowId, CursorRole)>,
    }

    impl FakePresenter {
        fn new() -> Self {
            Self {
                next: 0,
                created: Vec::new(),
                created_scales: Vec::new(),
                buffer_scales: Vec::new(),
                forced: Vec::new(),
                outputs: Vec::new(),
                presented: Vec::new(),
                destroyed: Vec::new(),
                regions: Vec::new(),
                updated: Vec::new(),
                pending_configure: None,
                layer_sizes: Vec::new(),
                accept_updates: false,
                log: Rc::new(RefCell::new(Vec::new())),
                outputs_calls: std::cell::Cell::new(0),
                cursors: Vec::new(),
            }
        }
    }

    impl WindowPresenter for FakePresenter {
        fn outputs(&self) -> Vec<OutputInfo> {
            self.outputs_calls.set(self.outputs_calls.get() + 1);
            self.outputs.clone()
        }

        fn create_window(&mut self, spec: WindowSpec, scale: i32) -> Result<WindowId, HostError> {
            self.created_scales.push(scale);
            self.next += 1;
            let id = WindowId(self.next);
            if let WindowKind::Layer(layer) = &spec.kind
                && let (SurfaceDimension::Px(width), SurfaceDimension::Px(height)) =
                    (layer.width, layer.height)
            {
                self.layer_sizes.push((id, width, height));
            }
            self.created.push(spec);
            self.log.borrow_mut().push(format!("create:{}", id.0));
            Ok(id)
        }

        fn set_buffer_scale(&mut self, window: WindowId, scale: i32) -> Result<(), HostError> {
            self.buffer_scales.push((window, scale));
            Ok(())
        }

        fn force_next_frame(&mut self, window: WindowId) -> Result<(), HostError> {
            self.forced.push(window);
            Ok(())
        }

        fn window_size_pending(&self, window: WindowId) -> bool {
            self.pending_configure == Some(window)
        }

        fn set_pointer_cursor(
            &mut self,
            window: WindowId,
            role: CursorRole,
        ) -> Result<(), HostError> {
            self.cursors.push((window, role));
            Ok(())
        }

        fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError> {
            if self.pending_configure == Some(window) {
                return Ok(());
            }
            self.presented
                .push((window, surface.width(), surface.height()));
            self.log.borrow_mut().push(format!("present:{}", window.0));
            Ok(())
        }

        fn set_input_region(
            &mut self,
            window: WindowId,
            region: &InputRegion,
        ) -> Result<(), HostError> {
            self.regions.push((window, region.clone()));
            self.log.borrow_mut().push(format!("region:{}", window.0));
            Ok(())
        }

        fn set_keyboard_mode(
            &mut self,
            _window: WindowId,
            _mode: KeyboardInteractivity,
        ) -> Result<(), HostError> {
            Ok(())
        }

        fn set_visible(&mut self, _window: WindowId, _visible: bool) -> Result<(), HostError> {
            Ok(())
        }

        fn destroy_window(&mut self, window: WindowId) -> Result<(), HostError> {
            self.destroyed.push(window);
            self.log.borrow_mut().push(format!("destroy:{}", window.0));
            Ok(())
        }

        fn update_window_spec(
            &mut self,
            window: WindowId,
            spec: &WindowSpec,
        ) -> Result<bool, HostError> {
            if !self.accept_updates {
                return Ok(false);
            }
            self.updated.push((window, spec.clone()));
            if let WindowKind::Layer(layer) = &spec.kind
                && let (SurfaceDimension::Px(width), SurfaceDimension::Px(height)) =
                    (layer.width, layer.height)
            {
                let previous = self
                    .layer_sizes
                    .iter()
                    .find(|(id, _, _)| *id == window)
                    .map(|(_, width, height)| (*width, *height));
                if previous != Some((width, height)) {
                    self.pending_configure = Some(window);
                    self.layer_sizes.retain(|(id, _, _)| *id != window);
                    self.layer_sizes.push((window, width, height));
                }
            }
            Ok(true)
        }
    }

    struct FakeApp {
        keys: Vec<String>,
        events: Vec<(String, String)>,
        rendered: Vec<(String, u32, u32, f64)>,
        rendered_generations: Vec<(String, u32, u32, f64, u64)>,
        layer_margins: i32,
        layer_height: u32,
        layer_keyboard: KeyboardInteractivity,
        layer_region: Option<InputRegion>,
        layer_blur: Option<InputRegion>,
        content_extent: Option<ContentExtent>,
        content_generation: u64,
        revision: Option<u64>,
        bindings_calls: std::cell::Cell<usize>,
        cursor: CursorRole,
        resize_from_x: Option<f64>,
    }

    impl FakeApp {
        fn new(keys: &[&str]) -> Self {
            Self {
                keys: keys.iter().map(|key| (*key).to_string()).collect(),
                events: Vec::new(),
                rendered: Vec::new(),
                rendered_generations: Vec::new(),
                layer_margins: 0,
                layer_height: 10,
                layer_keyboard: KeyboardInteractivity::None,
                layer_region: None,
                layer_blur: None,
                content_extent: None,
                content_generation: 0,
                revision: None,
                bindings_calls: std::cell::Cell::new(0),
                cursor: CursorRole::Default,
                resize_from_x: None,
            }
        }
    }

    fn xdg_spec(title: &str) -> WindowSpec {
        WindowSpec::xdg("app.test", title, WindowSizeRules::pinned(40, 20))
    }

    impl WindowApplication for FakeApp {
        fn window_bindings_revision(&self) -> Option<u64> {
            self.revision
        }

        fn window_bindings(&self) -> Vec<WindowBinding> {
            self.bindings_calls.set(self.bindings_calls.get() + 1);
            self.keys
                .iter()
                .enumerate()
                .map(|(index, key)| {
                    let spec = if key == "layer" {
                        let mut layer = LayerSurfaceSpec::new("test-layer", Layer::Overlay)
                            .anchors(Anchors::TOP)
                            .keyboard(self.layer_keyboard)
                            .size(
                                SurfaceDimension::Px(30),
                                SurfaceDimension::Px(self.layer_height),
                            )
                            .margins(Margins::all(self.layer_margins));
                        if let Some(blur) = &self.layer_blur {
                            layer = layer.blur_region(blur.clone());
                        }
                        WindowSpec::layer(layer)
                    } else {
                        let _ = index;
                        xdg_spec(key)
                    };
                    let binding = WindowBinding::new(key.clone(), spec);
                    if key == "layer"
                        && let Some(region) = &self.layer_region
                    {
                        binding.input_region(region.clone())
                    } else {
                        binding
                    }
                })
                .collect()
        }

        fn window_content_extent(&self, key: &str) -> Option<ContentExtent> {
            (key == "layer" || key == "main")
                .then_some(self.content_extent)
                .flatten()
        }

        fn window_content_generation(&self, _key: &str) -> u64 {
            self.content_generation
        }

        fn window_event(&mut self, key: &str, event: &WindowEvent) {
            let label = match event {
                WindowEvent::Configure { .. } => "configure",
                WindowEvent::Close(_) => "close",
                WindowEvent::Focus { focused, .. } if *focused => "focus",
                WindowEvent::Focus { .. } => "unfocus",
                WindowEvent::Pointer { .. } => "pointer",
                WindowEvent::DndEnter { .. } => "dnd-enter",
                WindowEvent::DndMotion { .. } => "dnd-motion",
                WindowEvent::DndLeave { .. } => "dnd-leave",
                WindowEvent::DndDrop { .. } => "dnd-drop",
                WindowEvent::DragSourceFinished { .. } => "drag-source-finished",
                WindowEvent::Touch { .. } => "touch",
                WindowEvent::Key { .. } => "key",
            };
            self.events.push((key.to_string(), label.to_string()));
        }

        fn render_window(
            &mut self,
            key: &str,
            width: u32,
            height: u32,
            scale: f64,
        ) -> Result<ImageSurface, String> {
            self.rendered.push((key.to_string(), width, height, scale));
            let surface = ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                .map_err(|error| error.to_string())?;
            Ok(surface)
        }

        fn render_window_generation(
            &mut self,
            key: &str,
            width: u32,
            height: u32,
            scale: f64,
            content_generation: u64,
        ) -> Result<ImageSurface, String> {
            self.rendered_generations.push((
                key.to_string(),
                width,
                height,
                scale,
                content_generation,
            ));
            self.render_window(key, width, height, scale)
        }

        fn pointer_cursor(&self, _key: &str, x: f64, _y: f64) -> CursorRole {
            if self.resize_from_x.is_some_and(|start| x >= start) {
                CursorRole::EwResize
            } else {
                self.cursor
            }
        }
    }

    #[test]
    fn pointer_enter_applies_role_and_motion_updates_it() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        app.resize_from_x = Some(40.0);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Enter,
                    source: crate::event::InputSource::Pointer,
                    x: 50.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors, vec![(id, CursorRole::EwResize)]);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Motion,
                    source: crate::event::InputSource::Pointer,
                    x: 10.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(
            presenter.cursors,
            vec![(id, CursorRole::EwResize), (id, CursorRole::Default)]
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Leave,
                    source: crate::event::InputSource::Pointer,
                    x: 50.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors.last(), Some(&(id, CursorRole::Default)));
    }

    #[test]
    fn pointer_enter_with_default_role_applies_default_shape() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Enter,
                    source: crate::event::InputSource::Pointer,
                    x: 12.0,
                    y: 8.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors, vec![(id, CursorRole::Default)]);
    }

    #[test]
    fn pointer_cursor_follows_app_role_and_resets_on_leave() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("main").unwrap();
        app.cursor = CursorRole::EwResize;
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Motion,
                    source: crate::event::InputSource::Pointer,
                    x: 12.0,
                    y: 8.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors, vec![(id, CursorRole::EwResize)]);
        assert!(
            app.events
                .iter()
                .any(|(key, label)| key == "main" && label == "pointer")
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Leave,
                    source: crate::event::InputSource::Pointer,
                    x: 0.0,
                    y: 0.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors.last(), Some(&(id, CursorRole::Default)));
        let _ = bridge.present_dirty(&mut presenter, &mut app).unwrap();
    }

    #[test]
    fn sync_with_no_bindings_skips_output_queries() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let app = FakeApp::new(&[]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.outputs_calls.get(), 0);
        assert!(bridge.is_empty());

        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.outputs_calls.get(), 1);
        app.keys.clear();
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(bridge.is_empty());
    }

    #[test]
    fn sync_reuses_cached_bindings_for_unchanged_revision() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        app.revision = Some(7);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(app.bindings_calls.get(), 1);
        let outputs = presenter.outputs_calls.get();
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(app.bindings_calls.get(), 1);
        assert_eq!(presenter.outputs_calls.get(), outputs + 1);
        app.revision = Some(8);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(app.bindings_calls.get(), 2);
    }

    #[test]
    fn sync_creates_dedupes_and_destroys_host_windows() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["one", "two"]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 2);
        assert_eq!(bridge.len(), 2);
        assert_eq!(bridge.window_id("one"), Some(WindowId(1)));
        assert_eq!(bridge.key_for(WindowId(2)), Some("two"));

        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 2);

        app.keys = vec!["two".to_string()];
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.destroyed, vec![WindowId(1)]);
        assert_eq!(bridge.len(), 1);
        assert_eq!(bridge.window_id("one"), None);
    }

    #[test]
    fn events_route_by_key_and_present_only_configured_dirty_windows() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(2.0);
        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);

        let handled = bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: WindowId(1),
                    width: 80,
                    height: 40,
                },
            )
            .unwrap();
        assert!(handled);
        assert!(bridge.is_configured(WindowId(1)));
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented, vec![(WindowId(1), 80, 40)]);
        assert_eq!(app.rendered, vec![("main".to_string(), 80, 40, 2.0)]);

        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        assert!(
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Pointer {
                        window: WindowId(1),
                        kind: PointerKind::Motion,
                        source: crate::event::InputSource::Pointer,
                        x: 3.0,
                        y: 4.0,
                        modifiers: Default::default(),
                        serial: None,
                    },
                )
                .unwrap()
        );
        bridge.mark_all_dirty();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(
            app.events,
            vec![
                ("main".to_string(), "configure".to_string()),
                ("main".to_string(), "pointer".to_string())
            ]
        );
    }

    #[test]
    fn configure_event_forces_the_next_present_to_commit() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 40,
                    height: 20,
                },
            )
            .unwrap();
        assert_eq!(presenter.forced, vec![id]);
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented, vec![(id, 40, 20)]);
    }

    #[test]
    fn window_infos_labels_and_tracked_present_report_ids() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main", "layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(
            bridge
                .window_infos()
                .iter()
                .map(|info| (info.id, info.label.as_str(), info.configured))
                .collect::<Vec<_>>(),
            vec![
                (WindowId(1), "test-layer", false),
                (WindowId(2), "app.test", false)
            ]
        );
        let configured = WindowEvent::Configure {
            window: WindowId(1),
            width: 30,
            height: 10,
        };
        bridge
            .handle_event(&mut presenter, &mut app, &configured)
            .unwrap();
        assert!(!bridge.mark_window_dirty(WindowId(2)));
        assert!(bridge.mark_window_dirty(WindowId(1)));
        let mut presented = Vec::new();
        let count = bridge
            .present_dirty_with(&mut presenter, &mut app, |id| presented.push(id))
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(presented, vec![WindowId(1)]);
    }

    #[test]
    fn close_event_destroys_the_window_and_unknown_events_are_ignored() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["a", "b"]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(
            !bridge
                .handle_event(&mut presenter, &mut app, &WindowEvent::Close(WindowId(99)))
                .unwrap()
        );
        assert!(
            bridge
                .handle_event(&mut presenter, &mut app, &WindowEvent::Close(WindowId(1)))
                .unwrap()
        );
        assert_eq!(presenter.destroyed, vec![WindowId(1)]);
        assert_eq!(bridge.len(), 1);
        assert_eq!(bridge.window_id("a"), None);
        assert_eq!(app.events, vec![("a".to_string(), "close".to_string())]);
    }

    #[test]
    fn input_region_is_applied_on_create_and_when_it_changes() {
        struct RegionApp {
            region: InputRegion,
        }
        impl WindowApplication for RegionApp {
            fn window_bindings(&self) -> Vec<WindowBinding> {
                vec![WindowBinding::new("main", xdg_spec("main")).input_region(self.region.clone())]
            }
            fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
            fn render_window(
                &mut self,
                _key: &str,
                width: u32,
                height: u32,
                _scale: f64,
            ) -> Result<ImageSurface, String> {
                ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                    .map_err(|error| error.to_string())
            }
        }
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut region = InputRegion::new();
        region.add(tinshell_window::RectI::new(0, 0, 10, 10));
        let mut app = RegionApp {
            region: region.clone(),
        };
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.regions.len(), 1);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.regions.len(), 1);

        let mut next = InputRegion::new();
        next.add(tinshell_window::RectI::new(0, 0, 20, 20));
        app.region = next;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.regions.len(), 2);
        assert_eq!(presenter.regions[1].1.rects()[0].width, 20);
    }

    #[test]
    fn output_event_reaches_app_and_marks_windows_dirty() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: WindowId(1),
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        bridge.output_event(
            &mut app,
            &OutputEvent {
                output: crate::event::OutputInfo::default(),
                change: Default::default(),
            },
        );
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    }

    struct ScaledApp {
        entries: Vec<(String, WindowSpec)>,
        rendered: Vec<(String, u32, u32, f64)>,
    }

    impl ScaledApp {
        fn new(entries: Vec<(&str, WindowSpec)>) -> Self {
            Self {
                entries: entries
                    .into_iter()
                    .map(|(key, spec)| (key.to_string(), spec))
                    .collect(),
                rendered: Vec::new(),
            }
        }
    }

    impl WindowApplication for ScaledApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            self.entries
                .iter()
                .map(|(key, spec)| WindowBinding::new(key.clone(), spec.clone()))
                .collect()
        }

        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

        fn render_window(
            &mut self,
            key: &str,
            width: u32,
            height: u32,
            scale: f64,
        ) -> Result<ImageSurface, String> {
            self.rendered.push((key.to_string(), width, height, scale));
            let pixel_width = (f64::from(width) * scale).round().max(1.0) as i32;
            let pixel_height = (f64::from(height) * scale).round().max(1.0) as i32;
            ImageSurface::create(cairo::Format::ARgb32, pixel_width, pixel_height)
                .map_err(|error| error.to_string())
        }
    }

    fn output(id: u32, scale: i32) -> OutputInfo {
        OutputInfo {
            id: OutputId(id),
            scale,
            ..OutputInfo::default()
        }
    }

    fn lock_spec() -> WindowSpec {
        WindowSpec::session_lock(SessionLockSpec::new("app.test", Vec::new()))
    }

    fn configure_main(
        presenter: &mut FakePresenter,
        bridge: &mut WindowBridge,
        app: &mut ScaledApp,
    ) {
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                presenter,
                app,
                &WindowEvent::Configure {
                    window: id,
                    width: 80,
                    height: 40,
                },
            )
            .unwrap();
    }

    #[test]
    fn bridge_initializes_scale_from_outputs_before_first_render() {
        let mut presenter = FakePresenter::new();
        presenter.outputs = vec![output(1, 1), output(2, 2)];
        let mut bridge = WindowBridge::new(1.0);
        let mut app = ScaledApp::new(vec![("main", xdg_spec("main"))]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(bridge.scale(), 2.0);
        assert_eq!(presenter.created_scales, vec![2]);

        configure_main(&mut presenter, &mut bridge, &mut app);
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(app.rendered, vec![("main".to_string(), 80, 40, 2.0)]);
        assert_eq!(presenter.presented, vec![(WindowId(1), 160, 80)]);
    }

    #[test]
    fn output_scale_change_updates_existing_window_scale_and_rerenders() {
        let mut presenter = FakePresenter::new();
        presenter.outputs = vec![output(1, 1)];
        let mut bridge = WindowBridge::new(1.0);
        let mut app = ScaledApp::new(vec![("main", xdg_spec("main"))]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created_scales, vec![1]);
        configure_main(&mut presenter, &mut bridge, &mut app);
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented, vec![(WindowId(1), 80, 40)]);

        presenter.outputs = vec![output(1, 2)];
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.buffer_scales, vec![(WindowId(1), 2)]);
        assert!(bridge.has_dirty());
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(
            app.rendered.last(),
            Some(&("main".to_string(), 80, 40, 2.0))
        );
        assert_eq!(presenter.presented.last(), Some(&(WindowId(1), 160, 80)));

        let rendered = app.rendered.len();
        let presented = presenter.presented.len();
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.buffer_scales.len(), 1);
        assert!(!bridge.has_dirty());
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        assert_eq!(app.rendered.len(), rendered);
        assert_eq!(presenter.presented.len(), presented);
    }

    #[test]
    fn session_lock_windows_use_their_output_scale() {
        let mut presenter = FakePresenter::new();
        presenter.outputs = vec![output(1, 1), output(2, 2)];
        let mut bridge = WindowBridge::new(1.0);
        let mut app = ScaledApp::new(vec![("lock-0", lock_spec()), ("lock-1", lock_spec())]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(bridge.scale(), 2.0);
        assert_eq!(presenter.created_scales, vec![1, 2]);
        for (id, width) in [(WindowId(1), 80), (WindowId(2), 80)] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Configure {
                        window: id,
                        width,
                        height: 40,
                    },
                )
                .unwrap();
        }
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 2);
        assert_eq!(
            app.rendered,
            vec![
                ("lock-0".to_string(), 80, 40, 1.0),
                ("lock-1".to_string(), 80, 40, 2.0),
            ]
        );
        assert_eq!(
            presenter.presented,
            vec![(WindowId(1), 80, 40), (WindowId(2), 160, 80)]
        );

        presenter.outputs = vec![output(1, 2), output(2, 1)];
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(
            presenter.buffer_scales,
            vec![(WindowId(1), 2), (WindowId(2), 1)]
        );
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 2);
        assert_eq!(
            presenter.presented[2..],
            [(WindowId(1), 160, 80), (WindowId(2), 80, 40)]
        );
    }

    #[test]
    fn session_lock_scale_follows_output_id_after_output_removal() {
        let mut presenter = FakePresenter::new();
        presenter.outputs = vec![output(1, 2), output(2, 1), output(3, 3)];
        let mut bridge = WindowBridge::new(1.0);
        let mut app = ScaledApp::new(vec![("lock-0", lock_spec()), ("lock-1", lock_spec())]);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created_scales, vec![2, 1]);
        assert_eq!(bridge.window_id("lock-0"), Some(WindowId(1)));
        assert_eq!(bridge.window_id("lock-1"), Some(WindowId(2)));

        presenter.outputs = vec![output(2, 1), output(3, 3)];
        app.entries.retain(|(key, _)| key == "lock-1");
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.destroyed, vec![WindowId(1)]);
        assert!(presenter.buffer_scales.is_empty());

        app.entries.push(("lock-2".to_string(), lock_spec()));
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created_scales.last(), Some(&3));
        assert_eq!(bridge.window_id("lock-2"), Some(WindowId(3)));

        presenter.outputs = vec![output(2, 1), output(3, 2)];
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.buffer_scales, vec![(WindowId(3), 2)]);
    }

    #[test]
    fn runtime_implements_the_presenter_and_reports_not_connected() {
        let mut runtime = Runtime::new().unwrap();
        let mut bridge = WindowBridge::new(1.0);
        let app = FakeApp::new(&["main"]);
        let error = bridge.sync(&mut runtime, &app).unwrap_err();
        assert!(matches!(error, BridgeError::Host(HostError::NotConnected)));
        let _ = runtime.poll(Some(std::time::Duration::ZERO));
        fn assert_presenter<T: WindowPresenter>() {}
        assert_presenter::<Runtime>();
    }

    #[test]
    fn idle_bridge_skips_render_and_present_until_dirty_mark() {
        let mut presenter = FakePresenter::new();
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        bridge.sync(&mut presenter, &app).unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: WindowId(1),
                    width: 80,
                    height: 40,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert!(!bridge.has_dirty());
        let rendered = app.rendered.len();
        let presented = presenter.presented.len();
        for _ in 0..10 {
            bridge.sync(&mut presenter, &app).unwrap();
            assert!(!bridge.has_dirty());
            assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        }
        assert_eq!(app.rendered.len(), rendered);
        assert_eq!(presenter.presented.len(), presented);

        bridge.mark_all_dirty();
        assert!(bridge.has_dirty());
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(app.rendered.len(), rendered + 1);
        assert_eq!(presenter.presented.len(), presented + 1);
        assert!(!bridge.has_dirty());
    }

    #[test]
    fn margin_only_update_keeps_window_identity_and_pointer_route() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        assert_eq!(presenter.created.len(), 1);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();

        app.layer_margins = 44;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 1);
        assert!(presenter.destroyed.is_empty());
        assert_eq!(bridge.window_id("layer"), Some(id));
        assert_eq!(presenter.updated.len(), 1);
        assert_eq!(presenter.updated[0].0, id);
        assert_eq!(
            presenter.updated[0].1,
            WindowSpec::layer(
                LayerSurfaceSpec::new("test-layer", Layer::Overlay)
                    .anchors(Anchors::TOP)
                    .size(SurfaceDimension::Px(30), SurfaceDimension::Px(10))
                    .margins(Margins::all(44))
            )
        );

        assert!(
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Pointer {
                        window: id,
                        kind: PointerKind::Motion,
                        source: crate::event::InputSource::Pointer,
                        x: 8.0,
                        y: 4.0,
                        modifiers: Default::default(),
                        serial: None,
                    },
                )
                .unwrap()
        );
        assert_eq!(
            app.events
                .last()
                .map(|(key, label)| (key.as_str(), label.as_str())),
            Some(("layer", "pointer"))
        );

        presenter.accept_updates = false;
        app.layer_margins = 60;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.destroyed, vec![id]);
        assert_eq!(presenter.created.len(), 2);
        assert_ne!(bridge.window_id("layer"), Some(id));
    }

    #[test]
    fn layer_resize_updates_in_place_and_presents_after_configure() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented, vec![(id, 30, 10)]);

        app.layer_height = 84;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 1, "resize must keep the window id");
        assert!(presenter.destroyed.is_empty());
        assert_eq!(presenter.updated.len(), 1);
        assert_eq!(presenter.updated[0].0, id);
        assert_eq!(bridge.window_id("layer"), Some(id));

        bridge.mark_all_dirty();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        assert!(bridge.has_dirty(), "pending resize keeps the window dirty");
        assert_eq!(
            presenter.presented,
            vec![(id, 30, 10)],
            "host holds present while the configure is pending"
        );
        presenter.pending_configure = None;
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 84,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented.last(), Some(&(id, 30, 84)));
        assert_eq!(presenter.created.len(), 1);
        assert!(presenter.destroyed.is_empty());
    }

    #[test]
    fn content_extent_reconciles_layer_size_in_place_even_on_cached_revision() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        app.revision = Some(3);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);

        app.content_extent = Some(ContentExtent::height(96));
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 1, "resize must keep the window id");
        assert!(presenter.destroyed.is_empty());
        assert_eq!(presenter.updated.len(), 1);
        assert_eq!(presenter.updated[0].0, id);
        match &presenter.updated[0].1.kind {
            WindowKind::Layer(layer) => {
                assert_eq!(layer.width, SurfaceDimension::Px(30));
                assert_eq!(layer.height, SurfaceDimension::Px(96));
            }
            other => panic!("expected layer spec, got {other:?}"),
        }
        assert!(bridge.has_dirty());

        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.updated.len(), 1, "unchanged extent is a no-op");
    }

    #[test]
    fn pending_extent_keeps_dirty_and_replays_without_another_dirty_mark() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        let rendered_before = app.rendered.len();

        app.content_extent = Some(ContentExtent::height(56));
        app.content_generation = 4;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.pending_configure, Some(id));
        assert!(bridge.has_dirty());
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        assert_eq!(app.rendered.len(), rendered_before);
        assert!(bridge.has_dirty(), "refused present must not clear dirty");

        presenter.pending_configure = None;
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 56,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(app.rendered.last(), Some(&("layer".into(), 30, 56, 1.0)));
        assert_eq!(
            app.rendered_generations.last(),
            Some(&("layer".into(), 30, 56, 1.0, 4))
        );
        assert_eq!(presenter.presented.last(), Some(&(id, 30, 56)));
        assert!(!bridge.has_dirty());
    }

    #[test]
    fn layer_extent_change_updates_input_and_blur_with_the_new_size() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        let presented_before = presenter.presented.len();

        let mut region = InputRegion::new();
        region.add(tinshell_window::RectI::new(0, 0, 30, 80));
        let mut blur = InputRegion::new();
        blur.add(tinshell_window::RectI::new(2, 2, 20, 60));
        app.content_extent = Some(ContentExtent::height(80));
        app.layer_region = Some(region.clone());
        app.layer_blur = Some(blur.clone());
        bridge.sync(&mut presenter, &app).unwrap();

        assert_eq!(presenter.updated.len(), 1);
        match &presenter.updated[0].1.kind {
            WindowKind::Layer(layer) => {
                assert_eq!(layer.height, SurfaceDimension::Px(80));
                assert_eq!(layer.blur_region, blur);
            }
            other => panic!("expected layer spec, got {other:?}"),
        }
        assert_eq!(presenter.regions.last(), Some(&(id, region)));
        assert_eq!(presenter.presented.len(), presented_before);
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);

        presenter.pending_configure = None;
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 80,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented.last(), Some(&(id, 30, 80)));
    }

    #[test]
    fn content_generation_and_extent_changes_invalidate_cached_frames() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(
            app.rendered_generations.last(),
            Some(&("layer".into(), 30, 10, 1.0, 0))
        );

        app.content_generation = 2;
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(bridge.has_dirty());
        assert!(presenter.forced.contains(&id));
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(
            app.rendered_generations.last(),
            Some(&("layer".into(), 30, 10, 1.0, 2))
        );

        app.content_extent = Some(ContentExtent::height(44));
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(bridge.has_dirty());
        presenter.pending_configure = None;
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 44,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(
            app.rendered_generations.last(),
            Some(&("layer".into(), 30, 44, 1.0, 2))
        );
    }

    #[test]
    fn xdg_card_windows_ignore_reported_content_extents() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["main"]);
        app.content_extent = Some(ContentExtent::new(900, 700));
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("main").unwrap();
        assert!(presenter.updated.is_empty());
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 40,
                    height: 20,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(app.rendered.last(), Some(&("main".into(), 40, 20, 1.0)));
        assert_eq!(presenter.updated.len(), 0);
    }

    #[test]
    fn layer_keyboard_change_keeps_window_mapped_without_recreate() {
        let mut presenter = FakePresenter::new();
        presenter.accept_updates = true;
        let mut bridge = WindowBridge::new(1.0);
        let mut app = FakeApp::new(&["layer"]);
        bridge.sync(&mut presenter, &app).unwrap();
        let id = bridge.window_id("layer").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: id,
                    width: 30,
                    height: 10,
                },
            )
            .unwrap();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        let before = presenter.presented.len();

        let mut region = InputRegion::new();
        region.add(tinshell_window::RectI::new(0, 0, 30, 10));
        app.layer_region = Some(region);
        app.layer_keyboard = KeyboardInteractivity::OnDemand;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 1);
        assert!(presenter.destroyed.is_empty());
        assert_eq!(presenter.updated.len(), 1);
        assert_eq!(presenter.presented.len(), before);
        assert_eq!(presenter.regions.len(), 1);
        bridge.mark_all_dirty();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
        assert_eq!(presenter.presented.last(), Some(&(id, 30, 10)));

        app.layer_keyboard = KeyboardInteractivity::None;
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 1);
        assert!(presenter.destroyed.is_empty());
        assert_eq!(presenter.updated.len(), 2);
        assert_eq!(presenter.presented.len(), before + 1);
    }

    #[test]
    fn bridge_error_variants_display_their_cause() {
        let error = BridgeError::Render {
            key: "notes-1".into(),
            message: "cairo error".into(),
        };
        assert!(error.to_string().contains("notes-1"));
        let runtime_error = RuntimeError::Loop("closed".into());
        assert!(runtime_error.to_string().contains("closed"));
        let event = RuntimeEvent::Timer(1);
        assert!(matches!(event, RuntimeEvent::Timer(1)));
    }
}
