//! Window attach bridge between an app and the shared window host.
//! The bridge creates host windows from [`WindowBinding`] values, routes window events by key and presents changed rendered frames.

use std::collections::BTreeMap;

use cairo::ImageSurface;
use tinshell_window::{
    ContentExtent, CursorRole, InputRegion, KeyboardInteractivity, SurfaceDimension, WindowKind,
    WindowSpec,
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

fn layer_configure_mismatch(spec: &WindowSpec, width: u32, height: u32) -> bool {
    let WindowKind::Layer(layer) = &spec.kind else {
        return false;
    };
    let axis_mismatch = |dimension: SurfaceDimension, value: u32| match dimension {
        SurfaceDimension::Px(px) => px != value,
        SurfaceDimension::Auto => false,
    };
    axis_mismatch(layer.width, width) || axis_mismatch(layer.height, height)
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
            let outputs = self.sorted_outputs(presenter);
            self.apply_output_scales(presenter, &outputs)?;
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
        self.reconcile_existing_windows(presenter, &wanted)?;
        let outputs = self.sorted_outputs(presenter);
        self.apply_output_scales(presenter, &outputs)?;
        let mut bound_lock_outputs: Vec<crate::event::OutputId> = self
            .windows
            .values()
            .filter_map(|bound| bound.lock_output)
            .collect();
        self.sync_remaining_windows(presenter, wanted, &outputs, &mut bound_lock_outputs)?;
        self.outputs_revision = outputs_revision;
        Ok(())
    }

    fn sorted_outputs<P: WindowPresenter + ?Sized>(&self, presenter: &P) -> Vec<OutputInfo> {
        let mut outputs = presenter.outputs();
        outputs.sort_by_key(|output| output.id);
        outputs
    }

    fn apply_output_scales<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
        outputs: &[OutputInfo],
    ) -> Result<(), BridgeError> {
        if !outputs.is_empty() {
            self.set_scale(presenter, shared_output_scale(outputs))?;
        }
        let lock_targets: Vec<(WindowId, f64)> = self
            .windows
            .iter()
            .filter_map(|(id, bound)| {
                let output_id = bound.lock_output?;
                let scale = output_scale_for(outputs, output_id).unwrap_or(self.scale);
                Some((*id, scale))
            })
            .collect();
        for (id, scale) in lock_targets {
            self.apply_window_scale(presenter, id, scale)?;
        }
        Ok(())
    }

    fn reconcile_existing_windows<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
        wanted: &BTreeMap<String, ResolvedBinding>,
    ) -> Result<(), BridgeError> {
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
            let (size_changed, changed, only_content) = match self.windows.get(&id) {
                Some(bound) => (
                    layer_dimensions(&bound.spec) != layer_dimensions(&resolved.binding.spec),
                    resolved.content_extent != bound.content_extent
                        || resolved.content_generation != bound.content_generation,
                    resolved.binding.spec == bound.spec
                        && resolved.content_extent == bound.content_extent,
                ),
                None => continue,
            };
            if only_content {
                if let Some(bound) = self.windows.get_mut(&id) {
                    bound.content_generation = resolved.content_generation;
                    bound.dirty = true;
                    presenter.force_next_frame(id)?;
                }
                continue;
            }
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
        Ok(())
    }

    fn sync_remaining_windows<P: WindowPresenter + ?Sized>(
        &mut self,
        presenter: &mut P,
        wanted: BTreeMap<String, ResolvedBinding>,
        outputs: &[OutputInfo],
        bound_lock_outputs: &mut Vec<crate::event::OutputId>,
    ) -> Result<(), BridgeError> {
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
                .and_then(|id| output_scale_for(outputs, id))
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
                // Only a configure during an in-flight layer resize can be stale.
                let stale = self.windows.get(&id).is_some_and(|window| {
                    window.awaiting_resize
                        && *width > 0
                        && *height > 0
                        && layer_configure_mismatch(&window.spec, *width, *height)
                });
                if stale {
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.awaiting_resize = true;
                    }
                    return Ok(true);
                }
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
mod tests;
