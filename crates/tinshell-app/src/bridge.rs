//! Window attach bridge between an app and the shared window host.
//!
//! An app declares its live windows as [`WindowBinding`] values. The bridge
//! creates the host windows, forwards window events by key and presents the
//! rendered frames for windows that changed.

use std::collections::BTreeMap;

use cairo::ImageSurface;
use tinshell_window::{InputRegion, KeyboardInteractivity, WindowKind, WindowSpec};

use crate::event::{OutputEvent, OutputInfo, WindowEvent, WindowId};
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
}

struct BoundWindow {
    key: String,
    spec: WindowSpec,
    input_region: Option<InputRegion>,
    width: u32,
    height: u32,
    configured: bool,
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

    fn refresh_descriptor(&mut self, binding: &WindowBinding) {
        if self.input_region != binding.input_region {
            self.input_region = binding.input_region.clone();
        }
        if self.spec != binding.spec {
            self.spec = binding.spec.clone();
        }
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
        if revision.is_some() && self.bindings_revision == revision {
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
        let mut wanted: BTreeMap<String, WindowBinding> = BTreeMap::new();
        for binding in bindings {
            wanted.insert(binding.key.clone(), binding);
        }

        let mut stale: Vec<WindowId> = Vec::new();
        let mut updates: Vec<(WindowId, WindowSpec)> = Vec::new();
        for (id, bound) in &self.windows {
            match wanted.get(&bound.key) {
                None => stale.push(*id),
                Some(binding) if binding.spec != bound.spec => {
                    updates.push((*id, binding.spec.clone()));
                }
                Some(_) => {}
            }
        }
        for id in stale {
            self.remove_window(presenter, id)?;
        }
        for (id, spec) in updates {
            if presenter.update_window_spec(id, &spec)? {
                if let Some(bound) = self.windows.get_mut(&id) {
                    bound.spec = spec;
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
        for (key, binding) in wanted {
            if let Some(id) = self.keys.get(&key).copied() {
                let window = self
                    .windows
                    .get_mut(&id)
                    .expect("key index matches window map");
                let region_changed = window.input_region != binding.input_region;
                window.refresh_descriptor(&binding);
                if region_changed && let Some(region) = &binding.input_region {
                    presenter.set_input_region(id, region)?;
                }
                continue;
            }
            let lock_output = if matches!(binding.spec.kind, WindowKind::SessionLock(_)) {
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
                    spec: binding.spec,
                    input_region: binding.input_region,
                    width,
                    height,
                    configured: false,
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
            let (width, height) = bound.configured_size();
            if width == 0 || height == 0 {
                continue;
            }
            let key = bound.key.clone();
            let scale = bound.scale;
            let surface = app
                .render_window(&key, width, height, scale)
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
        layer_margins: i32,
        layer_height: u32,
        layer_keyboard: KeyboardInteractivity,
        layer_region: Option<InputRegion>,
        revision: Option<u64>,
        bindings_calls: std::cell::Cell<usize>,
    }

    impl FakeApp {
        fn new(keys: &[&str]) -> Self {
            Self {
                keys: keys.iter().map(|key| (*key).to_string()).collect(),
                events: Vec::new(),
                rendered: Vec::new(),
                layer_margins: 0,
                layer_height: 10,
                layer_keyboard: KeyboardInteractivity::None,
                layer_region: None,
                revision: None,
                bindings_calls: std::cell::Cell::new(0),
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
                        WindowSpec::layer(
                            LayerSurfaceSpec::new("test-layer", Layer::Overlay)
                                .anchors(Anchors::TOP)
                                .keyboard(self.layer_keyboard)
                                .size(
                                    SurfaceDimension::Px(30),
                                    SurfaceDimension::Px(self.layer_height),
                                )
                                .margins(Margins::all(self.layer_margins)),
                        )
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

        fn window_event(&mut self, key: &str, event: &WindowEvent) {
            let label = match event {
                WindowEvent::Configure { .. } => "configure",
                WindowEvent::Close(_) => "close",
                WindowEvent::Focus { focused, .. } if *focused => "focus",
                WindowEvent::Focus { .. } => "unfocus",
                WindowEvent::Pointer { .. } => "pointer",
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
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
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
