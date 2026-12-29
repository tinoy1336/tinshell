use super::*;
use crate::event::{OutputId, PointerKind, RuntimeEvent};
use crate::runtime::RuntimeError;
use std::cell::RefCell;
use std::rc::Rc;
use tinshell_window::{
    Anchors, Layer, LayerSurfaceSpec, Margins, SessionLockSpec, SurfaceDimension, WindowSizeRules,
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

    fn set_pointer_cursor(&mut self, window: WindowId, role: CursorRole) -> Result<(), HostError> {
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
    layer_auto_width: bool,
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
            layer_auto_width: false,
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
                            if self.layer_auto_width {
                                SurfaceDimension::Auto
                            } else {
                                SurfaceDimension::Px(30)
                            },
                            SurfaceDimension::Px(self.layer_height),
                        )
                        .margins(Margins::all(self.layer_margins));
                    if let Some(blur) = &self.layer_blur {
                        layer = layer.blur_region(blur.clone());
                    }
                    WindowSpec::layer(layer)
                } else if key == "lock" {
                    WindowSpec::session_lock(tinshell_window::SessionLockSpec::new(
                        "test.lock",
                        Vec::new(),
                    ))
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
        self.rendered_generations
            .push((key.to_string(), width, height, scale, content_generation));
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

fn configure_main(presenter: &mut FakePresenter, bridge: &mut WindowBridge, app: &mut ScaledApp) {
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
                height: 10,
            },
        )
        .unwrap();
    assert_eq!(
        bridge.present_dirty(&mut presenter, &mut app).unwrap(),
        0,
        "stale configure before the resize settles must not present"
    );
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
fn first_layer_configure_adopts_compositor_size_before_any_resize() {
    let mut presenter = FakePresenter::new();
    presenter.accept_updates = true;
    let mut bridge = WindowBridge::new(1.0);
    let mut app = FakeApp::new(&["layer"]);
    app.layer_height = 10;
    bridge.sync(&mut presenter, &app).unwrap();
    let id = bridge.window_id("layer").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: id,
                width: 620,
                height: 420,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.presented, vec![(id, 620, 420)]);
}

#[test]
fn auto_width_layer_keeps_compositor_width_through_height_resize() {
    let mut presenter = FakePresenter::new();
    presenter.accept_updates = true;
    let mut bridge = WindowBridge::new(1.0);
    let mut app = FakeApp::new(&["layer"]);
    app.layer_auto_width = true;
    app.layer_height = 86;
    bridge.sync(&mut presenter, &app).unwrap();
    let id = bridge.window_id("layer").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: id,
                width: 1440,
                height: 86,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.presented.last(), Some(&(id, 1440, 86)));

    app.layer_height = 225;
    bridge.sync(&mut presenter, &app).unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: id,
                width: 1440,
                height: 225,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.presented.last(), Some(&(id, 1440, 225)));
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

#[test]
fn session_lock_content_generation_change_marks_dirty_without_recreating_surface() {
    let mut presenter = FakePresenter::new();
    let mut bridge = WindowBridge::new(1.0);
    let mut app = FakeApp::new(&["lock"]);
    bridge.sync(&mut presenter, &app).unwrap();
    let id = bridge.window_id("lock").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: id,
                width: 80,
                height: 40,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.created.len(), 1);

    app.content_generation = 7;
    bridge.sync(&mut presenter, &app).unwrap();
    assert_eq!(
        presenter.created.len(),
        1,
        "lock surface must not be recreated"
    );
    assert!(presenter.updated.is_empty());
    assert!(presenter.destroyed.is_empty());
    assert!(bridge.has_dirty());
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(
        app.rendered_generations.last(),
        Some(&("lock".into(), 80, 40, 1.0, 7))
    );
}
