use super::*;
use crate::app::{DockApp, MenuKind};
use crate::state::OverflowMode;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use tinshell_app::{
    AppEnv, AppIdentity, HostError, OutputEvent, OutputId, WindowBridge, WindowPresenter,
};
use tinshell_applets::domains::volume::{SpeakerKind, VolumeState};
use tinshell_paths::{MapEnv, Paths};
use tinshell_window::{SurfaceDimension, WindowKind};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn test_env(name: &str) -> AppEnv {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "tinshell-dock-host-{}-{name}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let env = MapEnv::new()
        .with("HOME", dir.join("home").to_string_lossy())
        .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
        .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
        .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
        .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
        .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
        .with("TINSHELL_DEV", "1")
        .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
        .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
        .with(
            "TINSHELL_GREETER_DIR",
            dir.join("greeter").to_string_lossy(),
        )
        .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
        .with(
            "TINSHELL_CRASH_LOG",
            dir.join("crash.log").to_string_lossy(),
        );
    let paths = Paths::resolve(&env).unwrap();
    AppEnv {
        identity: AppIdentity::development("dock", "dock"),
        paths,
    }
}

fn app(name: &str) -> DockApp {
    let env = test_env(name);
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(
        tinshell_applets::domains::notifications::NotificationsDomain::for_paths(&env.paths),
    ));
    let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
    let fake = std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
    app.external = fake.clone();
    app.models.external = Some(fake);
    app
}

fn settle_move_entry(app: &mut DockApp, mut t: u64) -> u64 {
    let limit = t + 60_000;
    while app.pending_move_request.is_some() || app.pending_move_entry.is_some() {
        let deadline = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        t = deadline;
        app.tick(t);
        assert!(t < limit, "move entry transition did not settle");
    }
    t
}

fn settle_move_entry_with_clock(app: &mut DockApp, mut t: u64) -> u64 {
    let limit = t + 60_000;
    while app.pending_move_request.is_some() || app.pending_move_entry.is_some() {
        let deadline = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        t = deadline;
        app.tick_with_clock(t, Some(DialTime::fixed(8, 9, 10)));
        assert!(t < limit, "move entry transition did not settle");
    }
    t
}

fn point_for(app: &DockApp, name: &str) -> (f64, f64) {
    let icon = app.typed_config.layout.icon_size;
    let geometry = app.row.geometry();
    let slot = app.row.entry(name).unwrap().slot - app.router.band_start;
    let row_coord = slot + icon / 2.0;
    let grow_coord = if geometry.grow_dir < 0 {
        app.typed_config.layout.pill_height - icon / 2.0
    } else {
        icon / 2.0
    };
    match geometry.row_axis {
        crate::layout::Axis::X => (row_coord, grow_coord),
        crate::layout::Axis::Y => (grow_coord, row_coord),
    }
}

fn layer_bounds(
    spec: &tinshell_window::LayerSurfaceSpec,
    screen_w: f64,
    screen_h: f64,
) -> (f64, f64, f64, f64) {
    let (width, height) = spec.wire_size();
    let width = f64::from(width);
    let height = f64::from(height);
    let margins = spec.margins;
    let x = if spec.anchors.contains(tinshell_window::Anchors::LEFT) {
        f64::from(margins.left)
    } else if spec.anchors.contains(tinshell_window::Anchors::RIGHT) {
        screen_w - f64::from(margins.right) - width
    } else {
        (screen_w - width) / 2.0
    };
    let y = if spec.anchors.contains(tinshell_window::Anchors::TOP) {
        f64::from(margins.top)
    } else if spec.anchors.contains(tinshell_window::Anchors::BOTTOM) {
        screen_h - f64::from(margins.bottom) - height
    } else {
        (screen_h - height) / 2.0
    };
    (x, y, width, height)
}

#[test]
fn dock_window_bindings_set_explicit_input_regions_for_hidden_and_open_layers() {
    let mut app = app("bindings");
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert_eq!(bindings.len(), 3);
    assert_eq!(bindings[0].key, "pill");
    assert_eq!(bindings[1].key, "menu");
    assert_eq!(bindings[2].key, "corner");
    assert!(
        bindings[0]
            .input_region
            .as_ref()
            .is_some_and(|region| !region.is_empty())
    );
    assert!(
        bindings[1]
            .input_region
            .as_ref()
            .is_some_and(InputRegion::is_empty),
        "closed menu needs an explicit empty input region"
    );
    assert!(
        bindings[2]
            .input_region
            .as_ref()
            .is_some_and(InputRegion::is_empty),
        "idle corner needs an explicit empty input region"
    );

    app.menus.open = Some(MenuKind::Wifi);
    app.sync_open_menu_panel();
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    let menu = bindings[1].input_region.as_ref().unwrap();
    let panel = app.menus.panel_rect.unwrap();
    assert!(panel.x > 0.0 && panel.y > 0.0);
    assert_eq!(menu_extent(&app), (560, 296));
    assert!(menu.contains(panel.x.round() as i32 + 1, panel.y.round() as i32 + 1));
    assert!(menu.contains(
        (panel.x + panel.width).round() as i32 - 1,
        (panel.y + panel.height).round() as i32 - 1
    ));
    assert!(!menu.contains(0, 0));

    app.menus.open = Some(MenuKind::ScreengrabCapture);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    let overlay = bindings[1].input_region.as_ref().unwrap();
    assert!(overlay.contains(0, 0));
    assert!(overlay.contains(141, 39));
    assert!(!overlay.contains(142, 40));

    app.menus.close();
    app.row.set_panel_open("volume", true);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    let corner = bindings[2].input_region.as_ref().unwrap();
    assert!(corner.contains(0, 0));
    assert!(corner.contains(159, 159));
    assert!(!corner.contains(160, 160));

    app.row.set_panel_open("volume", false);
    app.row.set_dock_visible(false, 0.0);
    app.router.set_ghosted(true, 0.0);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert!(
        bindings[0]
            .input_region
            .as_ref()
            .is_some_and(InputRegion::is_empty),
        "ghosted pill must not intercept pointer input"
    );
}

#[test]
fn menu_layer_reflows_with_rows_and_shrinks_empty_without_stale_region() {
    let mut app = app("menu-layer-size");
    assert_eq!(app.window_content_extent("pill"), None);
    let generation = app.window_content_generation("menu");
    app.menus.open = Some(MenuKind::Wifi);
    app.sync_open_menu_panel();
    assert_ne!(app.window_content_generation("menu"), generation);
    let one_row = app.menus.panel_rect.unwrap();
    assert_eq!(one_row.height, 56.0);
    assert_eq!(menu_extent(&app), (560, 296));
    app.models.wifi.enabled = true;
    app.models.wifi.connected = false;
    app.models.wifi.scanned = true;
    app.models.wifi.networks = (0..10)
        .map(|index| crate::menu::WifiNet {
            ssid: format!("Net{index}"),
            signal: 50,
            security: "wpa".into(),
            in_use: false,
        })
        .collect();
    app.sync_open_menu_panel();
    let overflow = menu_extent(&app);
    assert_eq!(overflow, (560, 296));
    let panel = app.menus.panel_rect.unwrap();
    assert_eq!(panel.height, 296.0);
    let menu_region = <DockApp as WindowApplication>::window_bindings(&app)[1]
        .input_region
        .clone()
        .unwrap();
    assert!(menu_region.contains(panel.x.round() as i32 + 1, panel.y.round() as i32 + 1));
    assert!(!menu_region.contains(0, 0));

    app.menus.panel_rect = None;
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert_eq!(app.window_content_extent("menu"), None);
    app.menus.open = Some(MenuKind::ScreengrabCapture);
    assert_eq!(app.window_content_extent("menu"), None);
    assert!(
        bindings[1]
            .input_region
            .as_ref()
            .is_some_and(InputRegion::is_empty),
        "empty menu layer keeps no stale clickable area"
    );
}

#[test]
fn pill_render_fills_configured_band_and_positions_visible_entries_at_their_slots() {
    let mut app = app("pill-band");
    app.apply_overflow_mode(OverflowMode::Auto);
    app.set_screen_size(1440.0, 900.0);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.tick(500);
    let old_start = app.router.band_start;
    let old_len = app.router.band_len;
    app.router.band_start = 1038.0;
    app.router.band_len = 394.0;
    app.router.band_applied_start = 1038.0;
    app.router.band_applied_len = 394.0;
    let mut surface = app.render_window("pill", 394, 140, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (394, 140));
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    let alpha_at = |data: &[u8], x: usize, y: usize| -> u8 { data[y * stride + x * 4 + 3] };
    let mut painted_right = 0u64;
    for y in 0..34 {
        for x in 300..394 {
            painted_right += u64::from(alpha_at(&data, x, y));
        }
    }
    assert!(painted_right > 0, "visible entries missing from band");
    let mut painted_left = 0u64;
    for y in 0..140 {
        for x in 0..200 {
            painted_left += u64::from(alpha_at(&data, x, y));
        }
    }
    assert_eq!(painted_left, 0, "hidden band area must stay transparent");
    app.router.band_start = old_start;
    app.router.band_len = old_len;
}

struct FramePresenter {
    next: u32,
    specs: BTreeMap<WindowId, (u32, u32)>,
    surface_sizes: BTreeMap<WindowId, (u32, u32)>,
    pending_configure: Vec<(WindowId, u32, u32)>,
    last_attempt: BTreeMap<WindowId, u64>,
    frames: Vec<(WindowId, u32, u32, u64, bool)>,
    attempts: Vec<(u32, u32, u64)>,
    duplicate_attempts: u32,
}

impl FramePresenter {
    fn new() -> Self {
        Self {
            next: 0,
            specs: BTreeMap::new(),
            surface_sizes: BTreeMap::new(),
            pending_configure: Vec::new(),
            last_attempt: BTreeMap::new(),
            frames: Vec::new(),
            attempts: Vec::new(),
            duplicate_attempts: 0,
        }
    }

    fn configure(&mut self, window: WindowId, width: u32, height: u32) {
        self.surface_sizes.insert(window, (width, height));
    }

    fn take_configured(&mut self) -> Vec<(WindowId, u32, u32)> {
        std::mem::take(&mut self.pending_configure)
    }
}

fn test_spec_size(spec: &WindowSpec) -> (u32, u32) {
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
        _ => (0, 0),
    }
}

impl WindowPresenter for FramePresenter {
    fn outputs(&self) -> Vec<OutputInfo> {
        Vec::new()
    }

    fn create_window(&mut self, spec: WindowSpec, _scale: i32) -> Result<WindowId, HostError> {
        self.next += 1;
        let id = WindowId(self.next);
        self.specs.insert(id, test_spec_size(&spec));
        Ok(id)
    }

    fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError> {
        let width = surface.width() as u32;
        let height = surface.height() as u32;
        if self
            .pending_configure
            .iter()
            .any(|(pending, _, _)| *pending == window)
        {
            return Ok(());
        }
        if let Some(target) = self.surface_sizes.get(&window).copied()
            && (width, height) != target
        {
            return Ok(());
        }
        let stride = surface.stride() as usize;
        let mut hash = 0xcbf29ce484222325u64;
        let mut right_edge = false;
        surface
            .with_data(|data| {
                for byte in &data[..stride * height as usize] {
                    hash ^= u64::from(*byte);
                    hash = hash.wrapping_mul(0x100000001b3);
                }
                right_edge = (0..height as usize)
                    .any(|y| data[y * stride + (width as usize - 1) * 4 + 3] > 0);
            })
            .unwrap();
        if self.last_attempt.get(&window) == Some(&hash) {
            self.duplicate_attempts += 1;
        }
        self.last_attempt.insert(window, hash);
        self.attempts.push((width, height, hash));
        self.frames.push((window, width, height, hash, right_edge));
        Ok(())
    }

    fn set_input_region(
        &mut self,
        _window: WindowId,
        _region: &tinshell_window::InputRegion,
    ) -> Result<(), HostError> {
        Ok(())
    }

    fn set_keyboard_mode(
        &mut self,
        _window: WindowId,
        _mode: tinshell_window::KeyboardInteractivity,
    ) -> Result<(), HostError> {
        Ok(())
    }

    fn set_visible(&mut self, _window: WindowId, _visible: bool) -> Result<(), HostError> {
        Ok(())
    }

    fn destroy_window(&mut self, _window: WindowId) -> Result<(), HostError> {
        Ok(())
    }

    fn update_window_spec(
        &mut self,
        window: WindowId,
        spec: &WindowSpec,
    ) -> Result<bool, HostError> {
        let size = test_spec_size(spec);
        let previous = self.specs.insert(window, size);
        if previous != Some(size) && self.surface_sizes.contains_key(&window) {
            self.pending_configure.push((window, size.0, size.1));
        }
        Ok(true)
    }
}

#[test]
fn first_overflow_open_after_mount_uses_the_preallocated_pill_extent() {
    let mut app = app("first-overflow-prealloc");
    app.tick(1);
    let icon = app.typed_config.layout.icon_size;
    let (alloc_start, alloc_end) = app.row.allocation_band(icon).unwrap();
    let initial = app.layer_specs()[0].clone();
    let (width, height) = initial.wire_size();
    assert_eq!(width, (alloc_end - alloc_start).round() as u32);
    assert_eq!(initial.margins.left, alloc_start.round() as i32);
    assert_eq!(
        f64::from(width) + alloc_start.round(),
        app.screen_size.0 - app.row.geometry().margin.right
    );

    let mut bridge = WindowBridge::new(1.0);
    let mut presenter = FramePresenter::new();
    bridge.sync(&mut presenter, &app).unwrap();
    let pill = bridge.window_id("pill").unwrap();
    presenter.configure(pill, width, height);
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: pill,
                width,
                height,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.frames[0].1, width);
    assert_eq!(presenter.frames[0].2, height);
    presenter.frames.clear();
    presenter.attempts.clear();
    presenter.duplicate_attempts = 0;

    let (x, y) = applet_point(&app, "overflow");
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Pointer {
                window: pill,
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
        )
        .unwrap();
    assert!(app.row.is_revealing());
    let revealed = app.layer_specs()[0].clone();
    assert_eq!(revealed.wire_size(), initial.wire_size());
    assert_eq!(revealed.margins, initial.margins);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(
        presenter.take_configured().is_empty(),
        "first reveal must not resize the preallocated pill layer"
    );
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    let (_, frame_w, frame_h, _, right_edge) = presenter.frames[0];
    assert_eq!((frame_w, frame_h), (width, height));
    assert!(
        right_edge,
        "first reveal frame must keep the dock right edge"
    );
}

#[test]
fn top_right_hover_reveal_keeps_anchor_extent_and_slowed_timeline() {
    let mut app = app("reveal-hover-frames");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.models.wifi.hidden = false;
    app.models.tablet_seeded = true;
    app.models.tablet = false;
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick_with_clock(1_000, Some(DialTime::fixed(12, 0, 0)));
    let resting = app.layer_specs()[0].clone();
    let (alloc_start, alloc_end) = app
        .row
        .allocation_band(app.typed_config.layout.icon_size)
        .unwrap();
    let alloc_width = (alloc_end - alloc_start).round() as u32;
    assert_eq!(resting.wire_size(), (alloc_width, 140));
    assert_eq!(resting.margins.left, alloc_start.round() as i32);
    let geometry = app.row.geometry().clone();
    let before = app.row.compute_offsets_for(&geometry, false);
    let after = app.row.compute_offsets_for(&geometry, true);
    let fanout: Vec<(String, f64, f64)> = after
        .iter()
        .filter_map(|(name, target)| {
            let start = before.get(name).copied()?;
            ((target - start).abs() >= 0.5).then(|| (name.clone(), start, *target))
        })
        .collect();
    assert_eq!(fanout.len(), 8);
    let overflow_slot = app.row.entry("overflow").unwrap().slot;
    assert_eq!(overflow_slot, 1318.0);

    let mut bridge = WindowBridge::new(1.0);
    let mut presenter = FramePresenter::new();
    bridge.sync(&mut presenter, &app).unwrap();
    let pill = bridge.window_id("pill").unwrap();
    let (rest_w, rest_h) = resting.wire_size();
    presenter.configure(pill, rest_w, rest_h);
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: pill,
                width: rest_w,
                height: rest_h,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    presenter.frames.clear();
    presenter.attempts.clear();
    presenter.duplicate_attempts = 0;

    let (x, y) = applet_point(&app, "overflow");
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        1_000,
    );
    let slot_duration = crate::row::overflow_eval_duration_ms(app.typed_config.timing.pill_anim);
    let duration_ms = slot_duration;
    let mut t = 1_000u64;
    let mut reveal_start: Option<u64> = None;
    let mut paced_frames = 0usize;
    let mut immediate_tick = false;
    let mut last_fingerprints: BTreeMap<&'static str, u64> = BTreeMap::new();
    let max_frames = (duration_ms / 16.0).ceil() as usize + 120;
    for _ in 0..max_frames {
        t = if immediate_tick {
            t + 1
        } else {
            app.next_deadline_ms().unwrap_or(t + 16).max(t + 1)
        };
        immediate_tick = false;
        app.tick_with_clock(t, Some(DialTime::fixed(12, 0, 0)));
        for (key, fingerprint) in app.scene_window_fingerprints() {
            if last_fingerprints.insert(key, fingerprint) != Some(fingerprint)
                && let Some(window) = bridge.window_id(key)
            {
                bridge.mark_window_dirty(window);
            }
        }
        bridge.sync(&mut presenter, &app).unwrap();
        if bridge.has_dirty() {
            let before_frames = presenter.frames.len();
            bridge.present_dirty(&mut presenter, &mut app).unwrap();
            let configured = presenter.take_configured();
            let was_resized = !configured.is_empty();
            for (id, width, height) in configured {
                presenter.configure(id, width, height);
                bridge
                    .handle_event(
                        &mut presenter,
                        &mut app,
                        &WindowEvent::Configure {
                            window: id,
                            width,
                            height,
                        },
                    )
                    .unwrap();
            }
            if was_resized {
                immediate_tick = true;
            }
            if presenter.frames.len() > before_frames {
                let Some((_, width, height, _, right_edge)) = presenter.frames.last().cloned()
                else {
                    unreachable!()
                };
                let spec = app.layer_specs()[0].clone();
                let (spec_w, spec_h) = spec.wire_size();
                assert_eq!(
                    (width, height),
                    (spec_w, spec_h),
                    "t={t}: buffer must match layer extent"
                );
                assert!(right_edge, "t={t}: right edge must stay painted");
                if let Some(start) = reveal_start {
                    let rel = t.saturating_sub(start) as f64;
                    assert_eq!(
                        app.row.entry("overflow").unwrap().slot,
                        overflow_slot,
                        "t={t}: overflow anchor moved"
                    );
                    let band_start = app.router.band_start;
                    let band_len = app.router.band_len;
                    let icon = app.typed_config.layout.icon_size;
                    assert!(
                        (app.row.entry("wifi").unwrap().slot + icon - band_start - band_len).abs()
                            <= 0.5,
                        "t={t}: right visible block drifted from band right edge"
                    );
                    if rel < duration_ms {
                        let slot_ease = 1.0 - (1.0 - rel / slot_duration).powi(3);
                        for (name, from, to) in &fanout {
                            let entry = app.row.entry(name).unwrap();
                            let expected_slot = from + (to - from) * slot_ease;
                            assert!(
                                (entry.slot - expected_slot).abs() <= 0.02,
                                "t={t} {name}: slot {} != slowed {expected_slot}",
                                entry.slot
                            );
                            assert!(!entry.hidden, "t={t} {name}: revealed applet stays painted");
                        }
                    } else {
                        for (name, _, to) in &fanout {
                            let entry = app.row.entry(name).unwrap();
                            assert!((entry.slot - to).abs() <= 0.02);
                            assert!(!entry.hidden);
                        }
                    }
                    paced_frames += 1;
                }
            }
        }
        if reveal_start.is_none() && app.row.is_revealing() {
            reveal_start = Some(t);
            assert_eq!(app.layer_specs()[0].wire_size(), (alloc_width, 140));
        }
        if let Some(start) = reveal_start
            && t >= start + duration_ms.ceil() as u64 + 20
            && !app.row.is_revealing()
            && !app.row.is_animating()
        {
            break;
        }
    }
    let start = reveal_start.expect("reveal did not begin");
    assert!(
        t >= start + duration_ms as u64,
        "reveal ended early at t={t}"
    );
    assert!(paced_frames >= 15, "too few reveal frames: {paced_frames}");
    // Slowed cubic easing quantizes to identical rasters in the subpixel tail.
    assert!(
        presenter.duplicate_attempts <= 12,
        "held/duplicate frame during reveal: {}",
        presenter.duplicate_attempts
    );
    assert_eq!(app.layer_specs()[0].wire_size(), (alloc_width, 140));
    assert_eq!(
        app.router.band_start.round() as i32,
        alloc_start.round() as i32
    );
    assert_eq!(app.router.band_len.round() as u32, alloc_width);
    for (name, _, to) in &fanout {
        let entry = app.row.entry(name).unwrap();
        assert!((entry.slot - to).abs() <= 0.02);
        assert!(!entry.hidden);
    }
}

#[test]
fn overflow_reveal_keeps_preallocated_target_band_before_animation() {
    let mut app = app("reveal-band");
    app.set_screen_size(1440.0, 900.0);
    app.commit_position("top-right");
    app.apply_overflow_mode(OverflowMode::Auto);
    app.sync_model_visibility();
    let resting_start = app.router.band_start;
    let resting_len = app.router.band_len;
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    let (x, y) = applet_point(&app, "overflow");
    let routed = app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        0,
    );
    assert!(
        routed
            .iter()
            .any(|event| matches!(event, RouteEvent::PressOpen { name, .. } if name == "overflow"))
    );
    assert!(app.row.is_revealing());
    assert_eq!(app.router.band_len, resting_len);
    assert_eq!(app.router.band_start, resting_start);
    assert_eq!(app.router.band_start + app.router.band_len, 1432.0);
    let spec = app.layer_specs()[0].wire_size();
    let rendered = app.render_window("pill", spec.0, spec.1, 1.0).unwrap();
    assert_eq!((rendered.width() as u32, rendered.height() as u32), spec);
}

#[test]
fn mode_change_animation_updates_band_intermediate_frames_and_input() {
    let mut app = app("mode-anim");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    let resting_start = app.router.band_start;
    let resting_len = app.router.band_len;
    let icon = app.typed_config.layout.icon_size;

    let duration =
        app.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    app.apply_overflow_mode_at(OverflowMode::Show, 1_000);
    assert!(app.row.is_animating());
    assert!(app.row.is_overflow_transitioning());
    assert!(app.row.blocks_interaction());
    assert_eq!(app.router.band_len, resting_len);
    assert_eq!(app.router.band_start, resting_start);
    let deadline = app.next_deadline_ms().expect("mode frame deadline");
    assert!(deadline <= 1_020, "deadline {deadline}");
    let volume = app.row.entry("volume").unwrap().clone();
    assert!(volume.hidden);
    let show_targets = app.row.compute_offsets_for(app.row.geometry(), false);
    app.tick(1_000 + (duration / 2.0) as u64);
    assert!(app.row.entry("volume").unwrap().hidden);
    assert!(app.row.transition_occluder_slot().is_some());
    app.tick(1_000 + duration as u64);
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert!(app.row.entry("volume").unwrap().hidden);
    app.tick(1_000 + (duration + duration / 2.0) as u64);
    let overflow_slot = app.row.entry("overflow").unwrap().slot;
    assert_eq!(app.row.transition_occluder_slot(), Some(overflow_slot));
    app.tick(1_000 + (2.0 * duration) as u64);
    assert!(!app.row.is_animating());
    assert!(!app.row.is_overflow_transitioning());
    assert!(!app.row.blocks_interaction());
    let volume = app.row.entry("volume").unwrap().clone();
    assert!(!volume.hidden);
    assert_eq!(volume.slot, show_targets["volume"]);
    assert!(
        app.router
            .hit(
                &app.row,
                &app.typed_config,
                volume.slot - app.router.band_start + icon / 2.0,
                icon / 2.0
            )
            .is_some()
    );

    let hide_start = 1_000 + (2.0 * duration) as u64 + 1_000;
    app.apply_overflow_mode_at(OverflowMode::Hide, hide_start);
    assert!(app.row.is_animating());
    assert!(app.row.is_overflow_transitioning());
    assert!(app.row.blocks_interaction());
    let wifi = app.row.entry("wifi").unwrap().clone();
    assert!(!wifi.hidden && !wifi.suppressed);
    assert!(
        app.router
            .hit(
                &app.row,
                &app.typed_config,
                wifi.slot - app.router.band_start + icon / 2.0,
                icon / 2.0
            )
            .is_none(),
        "reverse transition blocks applet hits"
    );
    assert_eq!(
        app.row.transition_occluder_slot(),
        None,
        "settled show frame starts unmasked"
    );
    let mut t = hide_start;
    let settle_limit = hide_start + (2.0 * duration) as u64 + 5_000;
    let mut saw_occluder = false;
    while app.row.is_animating() {
        t = app.next_deadline_ms().expect("transition frame").max(t + 1);
        app.tick(t);
        if app.row.transition_occluder_slot().is_some() {
            saw_occluder = true;
        }
        assert!(t < settle_limit, "reverse transition did not settle");
    }
    assert!(saw_occluder, "reverse sweep masks applets");
    assert!(!app.row.is_animating());
    assert!(!app.row.blocks_interaction());
    assert!(app.row.entry("wifi").unwrap().hidden);
    assert_eq!(app.row.mode(), OverflowMode::Hide);
    assert_eq!(app.router.band_len, resting_len);
    assert!(app.row.next_deadline_ms(t as f64).is_none());
}

#[test]
fn show_mode_top_right_orders_applets_then_overflow_clock() {
    let mut app = app("show-top-right-order");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("top-right");
    app.models.tablet_seeded = true;
    app.models.tablet = false;
    app.sync_model_visibility();
    app.tick(1_000);
    let expected: Vec<String> = app
        .typed_config
        .applets
        .iter()
        .filter(|name| *name != "workspaces" && *name != "keyboard")
        .cloned()
        .chain(["overflow".to_string()])
        .collect();
    let geometry = app.row.geometry().clone();
    let slots = crate::layout::row_offsets(
        &geometry,
        expected.len(),
        1440.0,
        900.0,
        &app.typed_config.layout,
    );
    let offsets = app.row.compute_offsets_for(&geometry, false);
    let overflow_slot = offsets["overflow"];
    for (name, slot) in expected.iter().zip(slots.iter()) {
        assert_eq!(offsets[name], *slot, "top-right show {name} slot");
        let entry = app.row.entry(name).unwrap();
        assert!(!entry.hidden, "top-right show {name} visible");
        assert_eq!(entry.slot, *slot, "top-right show {name} entry");
    }
    assert!(
        expected
            .iter()
            .filter(|name| *name != "overflow")
            .all(|name| offsets[name] < overflow_slot),
        "all applets sit left of the overflow clock on a right dock"
    );
    for name in ["workspaces", "keyboard"] {
        assert_eq!(offsets[name], overflow_slot);
        assert!(app.row.entry(name).unwrap().hidden);
    }
    let mut painted: Vec<(f64, String)> = expected
        .iter()
        .map(|name| (offsets[name], name.clone()))
        .collect();
    painted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
    assert_eq!(order, expected);
    assert_eq!(app.router.band_start + app.router.band_len, 1432.0);
    assert_eq!(*slots.last().unwrap(), overflow_slot);
}

#[test]
fn move_mode_drag_snaps_persists_and_double_click_rebuilds() {
    let mut app = app("move-drag");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    let icon = app.typed_config.layout.icon_size;
    app.run_step_action("overflow", 3, 1_000);
    let mut t = settle_move_entry(&mut app, 1_000);
    assert!(app.row.is_move_mode());
    assert_eq!(app.layer_specs()[0].wire_size().0 as f64, icon);
    let start_margins = app.layer_specs()[0].margins;
    let (x, y) = point_for(&app, "overflow");

    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(&mut app, PointerKind::Motion, x, y - 700.0, t + 50);
    assert!(app.row.is_moving_drag());
    assert_ne!(app.layer_specs()[0].margins, start_margins);
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y - 700.0,
        t + 100,
    );
    let snap = app.row.move_snap_pos().expect("snap target").to_string();
    assert_ne!(snap, "bottom-middle");
    assert_eq!(app.state.position(), snap);
    assert!(app.row.is_move_mode());
    let fly_end = t + 100 + app.typed_config.timing.move_snap.ceil() as u64 + 5;
    app.tick(fly_end);
    assert!(app.row.is_move_mode());
    t = fly_end + 100;

    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 50,
    );
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 100,
    );
    assert!(!app.row.is_move_mode());
    assert_eq!(app.row.geometry().position, snap);
    assert!(!app.move_pointer_down);
    assert_eq!(app.state.position(), snap);
    assert!(app.layer_specs()[0].wire_size().0 as f64 > icon);
}

#[test]
fn move_mode_double_click_cancels_and_timeout_rebuilds_at_committed_edge() {
    let mut app = app("move-cancel");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    let icon = app.typed_config.layout.icon_size;
    app.run_step_action("overflow", 3, 1_000);
    let mut t = settle_move_entry(&mut app, 1_000);
    let (x, y) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 50,
    );
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 100,
    );
    assert!(!app.row.is_move_mode());
    assert_eq!(app.row.geometry().position, "bottom-middle");
    assert_eq!(app.state.position(), "bottom-middle");
    assert!(app.layer_specs()[0].wire_size().0 as f64 > icon);

    t += 200;
    app.run_step_action("overflow", 3, t);
    t = settle_move_entry(&mut app, t);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(&mut app, PointerKind::Motion, x, y - 700.0, t + 50);
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y - 700.0,
        t + 100,
    );
    let snap = app.row.move_snap_pos().expect("snap target").to_string();
    let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
    app.tick(t + 100 + timeout + 1);
    assert!(!app.row.is_move_mode());
    assert_eq!(app.row.geometry().position, snap);
    assert_eq!(app.state.position(), snap);
}

#[test]
fn move_exit_waits_for_configured_pill_extent_before_presenting_larger_band() {
    for (label, cancel) in [("timeout", false), ("cancel", true)] {
        let mut app = app(&format!("move-exit-extent-{label}"));
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        let mut t = 1_000u64;
        while app.row.is_animating() {
            t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
            app.tick(t);
            assert!(t < 40_000);
        }
        let (mut bridge, mut presenter, pill, full_w, full_h) = configured_pill_bridge(&mut app);
        app.router.note_geometry_commit(-1_000.0);
        app.run_step_action("overflow", 3, t);
        t = settle_move_entry(&mut app, t);
        assert!(app.row.is_move_mode());
        let (collapsed_w, collapsed_h) = app.layer_specs()[0].wire_size();
        assert_ne!((collapsed_w, collapsed_h), (full_w, full_h));
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(
            presenter.take_configured(),
            vec![(pill, collapsed_w, collapsed_h)],
            "{label}: move mode requests collapsed extent"
        );
        presenter.configure(pill, collapsed_w, collapsed_h);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: pill,
                    width: collapsed_w,
                    height: collapsed_h,
                },
            )
            .unwrap();
        let _ = bridge.present_dirty(&mut presenter, &mut app).unwrap();
        presenter.frames.clear();
        t += 16;
        app.tick(t);
        if cancel {
            app.cancel_move_mode(t);
        } else {
            let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
            t += timeout + 1;
            app.tick(t);
        }
        assert!(!app.row.is_move_mode(), "{label}: exited move mode");
        let (expanded_w, expanded_h) = app.layer_specs()[0].wire_size();
        assert_eq!(
            (expanded_w, expanded_h),
            (full_w, full_h),
            "{label}: exit requests restored extent"
        );
        while app.row.is_animating() {
            t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
            app.host_tick(t);
            assert!(t < 60_000);
        }
        let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
        let overflow = app.row.entry("overflow").expect("overflow entry");
        assert_eq!(
            overflow.slot, offsets["overflow"],
            "{label}: overflow slot restored"
        );
        assert!(!overflow.panel_open, "{label}: overflow panel cleared");
        assert_eq!(
            overflow.panel_oh, app.typed_config.layout.icon_size,
            "{label}: overflow panel extent cleared"
        );
        assert!(
            !app.live.panel_open("overflow") && app.live.panel_growths().is_empty(),
            "{label}: stale overflow panel growth cleared"
        );
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(
            presenter.take_configured(),
            vec![(pill, expanded_w, expanded_h)],
            "{label}: exit requests one matching pill configure"
        );
        assert_eq!(
            bridge.present_dirty(&mut presenter, &mut app).unwrap(),
            0,
            "{label}: must not present before the expanded extent configures"
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: pill,
                    width: collapsed_w,
                    height: collapsed_h,
                },
            )
            .unwrap();
        assert_eq!(
            bridge.present_dirty(&mut presenter, &mut app).unwrap(),
            0,
            "{label}: stale collapsed configure must not present"
        );
        presenter.configure(pill, expanded_w, expanded_h);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: pill,
                    width: expanded_w,
                    height: expanded_h,
                },
            )
            .unwrap();
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(
            bridge.present_dirty(&mut presenter, &mut app).unwrap(),
            1,
            "{label}: presents at expanded extent"
        );
        let (_, fw, fh, _, _) = presenter.frames.last().cloned().unwrap();
        assert_eq!(
            (fw, fh),
            (expanded_w, expanded_h),
            "{label}: expanded frame uses matched extent"
        );
        let scene = crate::render::DockScene::from_row_in_band(
            &app.typed_config,
            &app.row,
            &app.clock,
            &app.samples,
            app.router.band_start,
            app.router.band_len,
        );
        let scene_overflow = scene
            .entries
            .iter()
            .find(|entry| entry.name == "overflow")
            .expect("scene overflow");
        assert!(!scene_overflow.panel_open);
        assert!(
            (scene_overflow.slot - (offsets["overflow"] - app.router.band_start)).abs() <= 1e-6,
            "{label}: overflow paints at its restored slot"
        );
    }
}

#[test]
fn move_mode_drag_clears_double_click_and_held_pointer_suspends_timeout() {
    let mut app = app("move-grab");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.run_step_action("overflow", 3, 1_000);
    let t = settle_move_entry(&mut app, 1_000);
    let (x, y) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(&mut app, PointerKind::Motion, x, y - 300.0, t + 40);
    assert!(app.row.is_moving_drag());
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y - 300.0,
        t + 100,
    );
    let snap = app.row.move_snap_pos().expect("snap target").to_string();
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 150,
    );
    assert!(app.row.is_move_mode());
    assert!(app.move_pointer_down);
    let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
    app.tick(t + 150 + timeout + 500);
    assert!(app.row.is_move_mode(), "held pointer suspends timeout");
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 5_000,
    );
    assert!(app.row.is_move_mode());
    app.tick(t + 5_000 + timeout + 1);
    assert!(!app.row.is_move_mode());
    assert_eq!(app.row.geometry().position, snap);
    assert_eq!(app.state.position(), snap);
}

#[test]
fn move_mode_touch_double_tap_cancels_but_drag_clears_press() {
    let mut app = app("move-touch");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.run_step_action("overflow", 3, 1_000);
    let mut t = settle_move_entry(&mut app, 1_000);
    assert!(app.row.is_move_mode());
    let (x, y) = point_for(&app, "overflow");
    send_touch(&mut app, TouchPhase::Down, x, y, t);
    send_touch(&mut app, TouchPhase::Up, x, y, t + 40);
    assert!(app.row.is_move_mode());
    send_touch(&mut app, TouchPhase::Down, x, y, t + 80);
    assert!(!app.row.is_move_mode());
    assert_eq!(app.row.geometry().position, "bottom-middle");
    assert_eq!(app.state.position(), "bottom-middle");
    assert!(!app.move_pointer_down);

    t += 200;
    app.run_step_action("overflow", 3, t);
    t = settle_move_entry(&mut app, t);
    send_touch(&mut app, TouchPhase::Down, x, y, t);
    send_touch(&mut app, TouchPhase::Motion, x, y + 40.0, t + 20);
    send_touch(&mut app, TouchPhase::Up, x, y + 40.0, t + 60);
    send_touch(&mut app, TouchPhase::Down, x, y, t + 200);
    assert!(app.row.is_move_mode(), "a touch drag is not a double tap");
}

#[test]
fn move_mode_drag_press_requires_the_overflow_disc() {
    let mut app = app("move-hit");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.run_step_action("overflow", 3, 1_000);
    let t = settle_move_entry(&mut app, 1_000);
    assert!(app.row.is_move_mode());
    let icon = app.typed_config.layout.icon_size;
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        icon / 2.0,
        icon / 2.0,
        t + 10,
    );
    assert!(!app.move_pointer_down);
    send_touch(&mut app, TouchPhase::Down, icon / 2.0, icon / 2.0, t + 20);
    assert!(!app.move_pointer_down);
    let (x, y) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 30,
    );
    assert!(app.move_pointer_down);
}

#[test]
fn move_cancel_rearms_hover_on_the_stationary_overflow_applet() {
    let mut app = app("move-rearm");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1_000.0);
    app.tick(500);
    app.router.note_geometry_commit(-1_000.0);
    let (ox, oy) = point_for(&app, "overflow");
    send_pointer(&mut app, PointerKind::Enter, ox, oy, 550);
    app.tick(610);
    assert!(app.row.is_overflow_panel_open());

    app.run_step_action("overflow", 3, 1_000);
    let mut t = settle_move_entry(&mut app, 1_000);
    assert!(app.row.is_move_mode());
    let icon = app.typed_config.layout.icon_size;
    let x = icon / 2.0;
    let y = icon / 2.0;
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 40,
    );
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 80,
    );
    assert!(!app.row.is_move_mode());
    assert!(app.row.is_overflow_transitioning());
    while app.row.is_animating() {
        t = app
            .next_deadline_ms()
            .expect("cancel reveal frame")
            .max(t + 1);
        app.tick(t);
        assert!(t < 60_000);
    }
    pointer_enter(&mut app, "overflow", t + 100);
    assert!(
        app.row.is_overflow_panel_open(),
        "the overflow applet opens again after cancel reveal settles"
    );
}

#[test]
fn rapid_pointer_sweep_opens_every_crossed_applet_without_waiting() {
    let mut app = app("fast-sweep");
    app.apply_overflow_mode(OverflowMode::Show);
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1_000.0);
    let names: Vec<String> = ["volume", "brightness", "wifi", "workspaces"]
        .into_iter()
        .filter(|name| app.row.entry(name).is_some_and(|entry| !entry.hidden))
        .map(str::to_string)
        .collect();
    assert!(names.len() >= 2);
    let (first_x, y) = point_for(&app, &names[0]);
    send_pointer(&mut app, PointerKind::Enter, first_x, y, 1_000);
    let mut now = 1_000;
    for name in names.iter().skip(1) {
        now += 8;
        let (x, _) = point_for(&app, name);
        send_pointer(&mut app, PointerKind::Motion, x, y, now);
        assert_eq!(
            app.panel_hub.current(),
            Some(name.as_str()),
            "{name} x={x} hover={} router={} entries={:?}",
            app.router.hover_target.as_deref().unwrap_or("null"),
            app.router.route_state_debug(&app.row, &app.typed_config),
            app.row
                .entries()
                .iter()
                .map(|entry| (entry.name.as_str(), entry.slot, entry.hidden))
                .collect::<Vec<_>>()
        );
        assert!(
            app.row.entry(name).unwrap().panel_open,
            "{name} opens immediately on a fast crossing"
        );
    }
}

#[test]
fn pointer_and_touch_window_events_route_through_input_router() {
    let mut app = app("route");
    app.apply_overflow_mode(OverflowMode::Show);
    app.register_window(WindowId(1), DockWindowRole::Pill);
    let window = WindowId(1);
    let (x, y) = point_for(&app, "wifi");
    let routed = app.handle_window_event(
        &WindowEvent::Pointer {
            window,
            kind: PointerKind::Press(0x110),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        100,
    );
    assert!(
        routed
            .iter()
            .any(|event| matches!(event, RouteEvent::PressOpen { name, .. } if name == "wifi"))
    );
    assert_eq!(app.panel_hub.current(), Some("wifi"));
    assert!(app.row.entry("wifi").unwrap().panel_open);
    assert_eq!(app.panel_auto_close.deadline_ms(), None);

    app.close_open_panel(100.0);
    let touched = app.handle_window_event(
        &WindowEvent::Touch {
            window,
            phase: TouchPhase::Down,
            id: 4,
            x,
            y,
        },
        200,
    );
    assert!(touched.iter().any(|event| matches!(
        event,
        RouteEvent::PressOpen {
            origin: PanelOrigin::Touch,
            ..
        }
    )));
    assert_eq!(app.panel_auto_close.timer_delay_ms(), Some(5000.0));
    app.handle_window_event(
        &WindowEvent::Touch {
            window,
            phase: TouchPhase::Up,
            id: 4,
            x,
            y,
        },
        200,
    );
    app.tick(5200);
    assert!(
        app.panel_hub.is_open(),
        "touch auto-close waits the leave grace"
    );
    assert_eq!(app.live.panel.leave_deadline_ms, Some(5420.0));
    app.tick(5420);
    assert!(app.live.panel.closing);
    app.tick(5570);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    app.tick(5720);
    assert!(!app.panel_hub.is_open());
    assert!(app.row.entry("wifi").is_some());
}

#[test]
fn hover_enter_opens_immediately_and_focus_is_tracked() {
    let mut app = app("focus");
    app.apply_overflow_mode(OverflowMode::Show);
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    let (x, y) = point_for(&app, "wifi");
    app.handle_window_event(
        &WindowEvent::Focus {
            window: WindowId(1),
            focused: true,
        },
        0,
    );
    assert!(app.input_focused());
    assert_eq!(app.focused_window(), Some(WindowId(1)));
    let routed = app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        10,
    );
    assert!(
        !routed
            .iter()
            .any(|event| matches!(event, RouteEvent::Enter(_)))
    );
    assert_eq!(app.panel_hub.current(), None);
    app.tick(70);
    assert_eq!(app.panel_hub.current(), Some("wifi"));
    assert!(app.row.entry("wifi").unwrap().panel_open);
    app.handle_window_event(
        &WindowEvent::Focus {
            window: WindowId(1),
            focused: false,
        },
        20,
    );
    assert!(!app.input_focused());
    assert_eq!(app.focused_window(), None);
}

#[test]
fn output_events_update_logical_screen_size_origin_and_rotation() {
    let mut app = app("output");
    let info = OutputInfo {
        id: OutputId(1),
        x: 1920,
        y: 120,
        mode_width: 3840,
        mode_height: 2160,
        scale: 2,
        transform: OutputTransform::Normal,
        ..OutputInfo::default()
    };
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: info,
            change: Default::default(),
        }),
        0,
    );
    assert_eq!(app.screen_size, (1920.0, 1080.0));
    assert_eq!(app.row.screen_size(), (1920.0, 1080.0));
    assert_eq!(app.output_origin(), (1920, 120));
    assert_eq!(app.output_ids(), vec![OutputId(1)]);

    let rotated = OutputInfo {
        id: OutputId(1),
        x: 0,
        y: 0,
        mode_width: 2880,
        mode_height: 1800,
        scale: 2,
        transform: OutputTransform::Rotate90,
        ..OutputInfo::default()
    };
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: rotated,
            change: Default::default(),
        }),
        0,
    );
    assert_eq!(app.screen_size, (900.0, 1440.0));
}

#[test]
fn output_transform_reflows_layers_offsets_and_input_end_to_end() {
    let mut app = app("output-reflow");
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Normal,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        0,
    );
    let before_spec = app.layer_specs()[0].clone();
    let before_offsets = app.row.compute_offsets();
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Rotate90,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        100,
    );
    assert_eq!(app.screen_size, (900.0, 1440.0));
    assert_eq!(app.row.screen_size(), (900.0, 1440.0));
    assert_eq!(app.row.geometry().position, "top-right");
    let after_spec = app.layer_specs()[0].clone();
    assert_eq!(after_spec.anchors, before_spec.anchors);
    assert_eq!(after_spec.margins.right, before_spec.margins.right);
    let (pill_w, pill_h) = after_spec.wire_size();
    assert_eq!(pill_h, 140);
    assert!(pill_w <= 900);
    assert_ne!(app.row.compute_offsets(), before_offsets);
    let extents = app
        .router
        .capture_region(&app.row, &app.typed_config)
        .extents()
        .expect("pill capture extents");
    assert!(extents.x >= 0 && extents.y >= 0);
    assert!(f64::from(extents.x) + f64::from(extents.width) <= 900.0 + 1.0);
    assert!(f64::from(extents.y) + f64::from(extents.height) <= 1440.0 + 1.0);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert!(
        bindings[0]
            .input_region
            .as_ref()
            .is_some_and(|region| !region.is_empty())
    );
    let mut surface = app
        .render_window("pill", pill_w.max(1), pill_h.max(1), 1.0)
        .unwrap();
    assert_eq!((surface.width(), surface.height()), (pill_w as i32, 140));
    assert!(rendered_alpha_sum(&mut surface) > 0);

    app.commit_position("left-middle");
    app.sync_model_visibility();
    app.tick(200);
    let vertical = app.layer_specs()[0].clone();
    assert!(vertical.anchors.contains(tinshell_window::Anchors::LEFT));
    assert_eq!(vertical.wire_size().0, 140);
    assert!(vertical.wire_size().1 <= 1440);

    app.menus.open = Some(MenuKind::ScreengrabCapture);
    app.menus.capture_video = false;
    let overlay = app.layer_specs()[1].clone();
    assert_eq!(overlay.wire_size(), (40, 142));
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    let region = bindings[1].input_region.as_ref().unwrap();
    assert!(region.contains(0, 0));
    assert!(region.contains(39, 141));
    assert!(!region.contains(40, 142));
}

#[test]
fn startup_fades_overflow_then_runs_hide_to_mode_transition() {
    for mode in [OverflowMode::Auto, OverflowMode::Show] {
        let mut app = app(&format!("startup-intro-{mode:?}"));
        app.backend = tinshell_applets::Backend::empty();
        app.state.set_overflow_mode_value(mode);
        app.apply_outputs(&[OutputInfo {
            id: OutputId(1),
            x: 0,
            y: 0,
            mode_width: 1440,
            mode_height: 900,
            scale: 1,
            ..OutputInfo::default()
        }]);
        assert!(app.startup_phase.is_none());
        app.register_window(WindowId(1), DockWindowRole::Pill);
        let (width, height) = app.layer_specs()[0].wire_size();
        app.handle_window_event(
            &WindowEvent::Configure {
                window: WindowId(1),
                width,
                height,
            },
            100,
        );
        assert_eq!(
            app.startup_phase,
            Some(crate::app::StartupPhase::Pending(mode))
        );
        assert_eq!(app.row.mode(), OverflowMode::Hide);
        assert!(!app.row.entry("overflow").unwrap().hidden);
        assert!(app.row.entry("volume").unwrap().hidden);

        app.tick(100);
        assert_eq!(
            app.startup_phase,
            Some(crate::app::StartupPhase::Fade(mode))
        );
        assert_eq!(app.opacity(100.0), 0.0);
        app.tick(200);
        assert!(app.opacity(200.0) > 0.0 && app.opacity(200.0) < 1.0);
        assert!(app.row.entry("volume").unwrap().hidden);
        app.tick(300);
        assert!(app.startup_phase.is_none());
        assert_eq!(app.row.mode(), mode);
        assert!(app.row.is_overflow_transitioning());
        assert!(app.row.entry("volume").unwrap().hidden);

        let mut t = 300u64;
        while app.row.is_animating() {
            t = app.next_deadline_ms().expect("startup frame").max(t + 1);
            app.tick(t);
            assert!(t < 30_000);
        }
        assert_eq!(
            app.row.entry("volume").unwrap().hidden,
            mode == OverflowMode::Auto
        );
        assert!(!app.row.entry("performance").unwrap().hidden);
        assert_eq!(app.opacity(t as f64), 1.0);
    }
}

#[test]
fn move_mode_entry_and_exit_play_mode_transition_and_crossfade_glyph() {
    let mut app = app("move-transitions");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.tick(1_000);

    app.run_step_action("overflow", 3, 1_000);
    assert_eq!(app.pending_move_entry, Some(OverflowMode::Show));
    assert!(app.row.is_overflow_transitioning());
    assert_eq!(app.row.mode(), OverflowMode::Hide);
    assert!(!app.row.is_move_mode());
    let t = settle_move_entry(&mut app, 1_000);
    assert!(app.row.is_move_mode());
    let frame = app.next_deadline_ms().expect("move glyph frame");
    app.tick(frame);
    let move_mid = overflow_move_glyph_fade(&app);
    assert!(
        move_mid > 0.0 && move_mid < 1.0,
        "move glyph crossfade mid {move_mid}"
    );
    app.tick(t + 500);
    assert!(overflow_move_glyph_fade(&app) > 0.999);

    let exit_ms = t + 16 + 300 + 100;
    app.commit_move_cancel(exit_ms as f64, InputSource::Pointer, Some((0.5, 0.5)));
    assert!(!app.row.is_move_mode());
    assert!(app.row.blocks_interaction());
    assert!(app.row.is_overflow_transitioning());
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert!(app.row.entry("volume").unwrap().hidden);
    let exit_frame = app.next_deadline_ms().expect("move exit glyph frame");
    app.tick(exit_frame);
    let exit_mid = overflow_move_glyph_fade(&app);
    assert!(
        exit_mid > 0.0 && exit_mid < 1.0,
        "exit move glyph crossfade mid {exit_mid}"
    );
    let mut now = exit_frame;
    while app.row.is_animating() || app.overflow_move_glyph.is_animating() {
        now = app
            .next_deadline_ms()
            .expect("move exit frame")
            .max(now + 1);
        app.tick(now);
        assert!(now < 60_000);
    }
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert!(!app.row.entry("performance").unwrap().hidden);
    assert!(!app.row.blocks_interaction());
    assert_eq!(overflow_move_glyph_fade(&app), 0.0);
}

#[test]
fn move_mode_from_open_overflow_panel_still_plays_hide_transition() {
    for mode in [OverflowMode::Auto, OverflowMode::Show] {
        let mut app = app(&format!("move-open-panel-{mode:?}"));
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(mode);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick(1_000);
        app.open_panel_from_route(
            "overflow",
            crate::input::PanelOrigin::Pointer,
            1_000.0,
            true,
        );
        let mut t = 1_000u64;
        let limit = t + 30_000;
        while app.row.is_revealing() || app.live.panel.is_animating() {
            t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
            app.tick(t);
            assert!(t < limit, "{mode:?}: overflow panel reveal did not settle");
        }
        assert!(
            app.live.panel_open("overflow"),
            "{mode:?}: overflow panel open"
        );
        let was_revealed = app.row.is_revealed();
        app.run_step_action("overflow", 3, t);
        let request_ms = t;
        assert_eq!(app.pending_move_request, Some(mode));
        assert_eq!(app.pending_move_entry, None);
        assert!(app.row.blocks_interaction());
        assert!(app.live.is_closing("overflow"));
        assert_eq!(app.live.panel_growth("overflow"), Some(1.0));
        assert!(!app.row.is_overflow_transitioning());
        assert!(!app.row.is_move_mode());
        t = app
            .next_deadline_ms()
            .expect("panel close frame")
            .max(t + 1);
        app.tick(t);
        let growth = app
            .live
            .panel_growth("overflow")
            .expect("panel still closing");
        assert!(
            growth > 0.0 && growth < 1.0,
            "{mode:?}: close growth {growth}"
        );
        let limit = t + 60_000;
        let mut saw_collapse = false;
        while app.pending_move_entry.is_none() {
            t = app.next_deadline_ms().expect("move ready frame").max(t + 1);
            app.tick(t);
            if app.row.is_revealing() {
                saw_collapse = true;
            }
            assert!(t < limit, "{mode:?}: move mode never became ready");
        }
        if was_revealed {
            assert!(saw_collapse, "{mode:?}: overflow reveal did not contract");
            assert!(
                t - request_ms < 2_000,
                "{mode:?}: move waited for overflow idle instead of collapsing"
            );
        }
        assert_eq!(app.pending_move_request, None);
        assert_eq!(app.pending_move_entry, Some(mode));
        assert!(app.row.is_overflow_transitioning());
        assert_eq!(app.row.mode(), OverflowMode::Hide);
        assert!(!app.row.is_move_mode());
        assert!(app.row.blocks_interaction());
        let t = settle_move_entry(&mut app, t);
        assert!(app.row.is_move_mode());
        assert!(!app.row.blocks_interaction());
        assert!(t > 1_000);
    }
}

#[test]
fn shutdown_collapses_to_hide_then_fades_with_input_blocked() {
    for mode in [OverflowMode::Show, OverflowMode::Auto, OverflowMode::Hide] {
        let mut app = app(&format!("shutdown-anim-{mode:?}"));
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(mode);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick(1_000);
        app.open_panel_from_route(
            "overflow",
            crate::input::PanelOrigin::Pointer,
            1_000.0,
            true,
        );
        let mut t = 1_000u64;
        let limit = t + 30_000;
        while app.row.is_revealing() || app.live.panel.is_animating() {
            t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
            app.tick(t);
            assert!(t < limit);
        }
        app.begin_shutdown(t);
        assert!(app.row.blocks_interaction(), "{mode:?}: input not blocked");
        assert_eq!(app.shutdown_phase, Some(crate::app::ShutdownPhase::Closing));
        assert!(app.live.is_closing("overflow"));
        assert_eq!(app.live.panel_growth("overflow"), Some(1.0));
        assert!(app.row.is_overflow_panel_open());
        assert!(!app.quit_requested);
        t = app
            .next_deadline_ms()
            .expect("shutdown close frame")
            .max(t + 1);
        app.tick(t);
        let growth = app
            .live
            .panel_growth("overflow")
            .expect("panel still closing");
        assert!(
            growth > 0.0 && growth < 1.0,
            "{mode:?}: shutdown close growth {growth}"
        );
        assert!(app.row.blocks_interaction());
        while app.shutdown_phase == Some(crate::app::ShutdownPhase::Closing) {
            t = app
                .next_deadline_ms()
                .expect("shutdown closing frame")
                .max(t + 1);
            app.tick(t);
            assert!(app.row.blocks_interaction());
            assert!(!app.quit_requested);
            assert!(t < limit, "{mode:?}: shutdown closing did not settle");
        }
        if mode != OverflowMode::Hide {
            assert_eq!(
                app.shutdown_phase,
                Some(crate::app::ShutdownPhase::Collapse)
            );
            assert!(app.row.is_overflow_transitioning());
            assert_eq!(app.row.mode(), OverflowMode::Hide);
            assert_eq!(app.opacity(t as f64), 1.0);
            while app.row.is_overflow_transitioning() {
                t = app
                    .next_deadline_ms()
                    .expect("shutdown collapse frame")
                    .max(t + 1);
                app.tick(t);
                assert!(app.row.blocks_interaction());
                assert!(!app.quit_requested);
                assert!(t < limit);
            }
            assert_eq!(app.shutdown_phase, Some(crate::app::ShutdownPhase::Fade));
            assert_eq!(app.opacity(t as f64), 1.0);
            let fade_start = t;
            t = app
                .next_deadline_ms()
                .expect("shutdown fade frame")
                .max(t + 1);
            app.tick(t);
            assert!(app.opacity(t as f64) < 1.0);
            assert!(app.opacity(t as f64) > 0.0);
            assert!(app.row.blocks_interaction());
            assert!(!app.quit_requested);
            assert!(t > fade_start);
        } else {
            assert_eq!(app.shutdown_phase, Some(crate::app::ShutdownPhase::Fade));
            assert_eq!(app.opacity(t as f64), 1.0);
        }
        while !app.quit_requested {
            t = app
                .next_deadline_ms()
                .expect("shutdown fade frame")
                .max(t + 1);
            app.tick(t);
            assert!(app.row.blocks_interaction());
            assert!(t < limit, "{mode:?}: shutdown did not finish");
        }
        assert_eq!(app.opacity(t as f64), 0.0);
        assert_eq!(app.row.mode(), OverflowMode::Hide);
        assert!(
            app.row
                .entries()
                .iter()
                .filter(|entry| entry.name != "overflow")
                .all(|entry| entry.hidden),
            "{mode:?}: only overflow applet should remain"
        );
        assert!(app.row.blocks_interaction());
    }
}

#[test]
fn queued_mode_switch_waits_for_move_exit() {
    let mut dock = app("move-queued-mode");
    dock.backend = tinshell_applets::Backend::empty();
    dock.set_screen_size(1440.0, 900.0);
    dock.apply_overflow_mode(OverflowMode::Auto);
    dock.commit_position("bottom-middle");
    dock.sync_model_visibility();
    dock.register_window(WindowId(1), DockWindowRole::Pill);
    dock.router.note_geometry_commit(-1_000.0);
    dock.tick(1_000);
    dock.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        1_000.0,
        true,
    );
    let mut t = 1_000u64;
    let limit = t + 30_000;
    while dock.row.is_revealing() || dock.live.panel.is_animating() {
        t = dock.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        dock.tick(t);
        assert!(t < limit, "overflow reveal did not settle");
    }
    dock.run_step_action("overflow", 1, t);
    assert_eq!(dock.state.overflow_mode(), "show");
    assert_eq!(dock.pending_overflow_transition, Some(OverflowMode::Show));
    assert_eq!(dock.row.mode(), OverflowMode::Auto);

    dock.run_step_action("overflow", 3, t);
    assert_eq!(dock.pending_overflow_transition, None);
    assert_eq!(dock.pending_move_request, Some(OverflowMode::Show));
    assert_eq!(dock.pending_move_entry, None);
    assert!(dock.live.is_closing("overflow"));
    assert!(!dock.row.is_overflow_transitioning());
    let ready_limit = t + 60_000;
    while dock.pending_move_entry.is_none() {
        t = dock
            .next_deadline_ms()
            .expect("move ready frame")
            .max(t + 1);
        dock.tick(t);
        assert!(t < ready_limit, "queued move never became ready");
    }
    assert_eq!(dock.pending_move_request, None);
    assert_eq!(dock.pending_move_entry, Some(OverflowMode::Show));
    assert_eq!(dock.row.mode(), OverflowMode::Hide);
    assert!(dock.row.is_overflow_transitioning());
    assert!(!dock.row.is_move_mode());

    t = settle_move_entry(&mut dock, t);
    assert!(dock.row.is_move_mode());
    assert_eq!(dock.move_return_mode, Some(OverflowMode::Show));
    assert_eq!(dock.state.overflow_mode(), "show");

    dock.commit_move_cancel(t as f64, InputSource::Pointer, Some((0.5, 0.5)));
    assert!(!dock.row.is_move_mode());
    assert!(dock.row.is_overflow_transitioning());
    assert_eq!(dock.row.mode(), OverflowMode::Show);
    assert_eq!(dock.pending_overflow_transition, None);
    let exit_limit = t + 30_000;
    while dock.row.is_animating() {
        t = dock.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        dock.tick(t);
        assert!(t < exit_limit, "move exit reveal did not settle");
    }
    assert_eq!(dock.row.mode(), OverflowMode::Show);
    assert_eq!(dock.state.overflow_mode(), "show");

    let mut during = app("move-queues-during");
    during.backend = tinshell_applets::Backend::empty();
    during.set_screen_size(1440.0, 900.0);
    during.apply_overflow_mode(OverflowMode::Auto);
    during.commit_position("bottom-middle");
    during.sync_model_visibility();
    during.register_window(WindowId(1), DockWindowRole::Pill);
    during.tick(1_000);
    during.run_step_action("overflow", 3, 1_000);
    let mut t2 = settle_move_entry(&mut during, 1_000);
    assert!(during.row.is_move_mode());
    during.begin_overflow_transition_request(OverflowMode::Show, t2);
    assert_eq!(during.pending_overflow_transition, Some(OverflowMode::Show));
    assert_eq!(during.state.overflow_mode(), "show");
    during.commit_move_cancel(t2 as f64, InputSource::Pointer, Some((0.5, 0.5)));
    assert_eq!(during.pending_overflow_transition, None);
    assert!(during.row.is_overflow_transitioning());
    assert_eq!(during.row.mode(), OverflowMode::Show);
    let limit = t2 + 30_000;
    while during.row.is_animating() {
        t2 = during.next_deadline_ms().unwrap_or(t2 + 16).max(t2 + 1);
        during.tick(t2);
        assert!(t2 < limit);
    }
    assert_eq!(during.row.mode(), OverflowMode::Show);
}

#[test]
fn double_click_move_cancel_blocks_input_until_exit_transition_settles() {
    for (mode, position) in [
        (OverflowMode::Show, "bottom-middle"),
        (OverflowMode::Auto, "bottom-middle"),
        (OverflowMode::Auto, "bottom-right"),
        (OverflowMode::Auto, "top-left"),
    ] {
        let mut app = app(&format!("move-double-exit-{mode:?}"));
        app.set_screen_size(1440.0, 900.0);
        app.models.tablet_seeded = true;
        app.models.tablet = false;
        app.apply_overflow_mode(mode);
        app.commit_position(position);
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick(1_000);
        app.run_step_action("overflow", 3, 1_000);
        let mut t = settle_move_entry(&mut app, 1_000);
        assert!(app.row.is_move_mode(), "{mode:?}: move mode active");
        let (x, y) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            t,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            t + 40,
        );
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            t + 80,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            t + 100,
        );
        assert!(
            !app.row.is_move_mode(),
            "{mode:?}: double-click cancels move"
        );
        assert!(
            app.row.is_overflow_transitioning(),
            "{mode:?}: exit animates"
        );
        assert!(
            app.row.blocks_interaction(),
            "{mode:?}: exit blocks interaction"
        );
        let before = app.panel_hub.current().map(str::to_string);
        let (px, py) = point_for(&app, "performance");
        assert!(
            app.handle_window_event(
                &WindowEvent::Pointer {
                    window: WindowId(1),
                    kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                    source: RuntimeInputSource::Pointer,
                    x: px,
                    y: py,
                    modifiers: Default::default(),
                    serial: None,
                },
                t + 120,
            )
            .is_empty(),
            "{mode:?}: click ignored during exit"
        );
        assert_eq!(
            app.panel_hub.current().map(str::to_string),
            before,
            "{mode:?}: panel unchanged"
        );
        let mut frames = 0usize;
        while app.row.is_overflow_transitioning() {
            t = app.next_deadline_ms().expect("exit frame").max(t + 1);
            app.tick(t);
            frames += 1;
            assert!(t < 30_000);
        }
        assert!(frames > 2, "{mode:?}: exit animation ran {frames} frames");
        assert_eq!(app.row.mode(), mode, "{mode:?}: exit returns to mode");
        assert!(!app.row.blocks_interaction(), "{mode:?}: input resumes");
    }
}

#[test]
fn double_tap_move_cancel_blocks_input_until_exit_transition_settles() {
    let mut app = app("move-double-tap-exit");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("bottom-right");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1_000.0);
    app.tick(1_000);
    app.run_step_action("overflow", 3, 1_000);
    let mut t = settle_move_entry(&mut app, 1_000);
    let (x, y) = point_for(&app, "overflow");
    send_touch(&mut app, TouchPhase::Down, x, y, t);
    send_touch(&mut app, TouchPhase::Up, x, y, t + 40);
    send_touch(&mut app, TouchPhase::Down, x, y, t + 80);
    assert!(!app.row.is_move_mode(), "double tap cancels move");
    assert!(app.row.is_overflow_transitioning(), "exit animates");
    assert!(app.row.blocks_interaction(), "exit blocks interaction");
    let before = app.panel_hub.current().map(str::to_string);
    let (px, py) = point_for(&app, "performance");
    assert!(
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Down,
                id: 2,
                x: px,
                y: py,
            },
            t + 120,
        )
        .is_empty(),
        "touch ignored during exit"
    );
    assert_eq!(
        app.panel_hub.current().map(str::to_string),
        before,
        "panel unchanged"
    );
    while app.row.is_overflow_transitioning() {
        t = app.next_deadline_ms().expect("exit frame").max(t + 1);
        app.tick(t);
        assert!(t < 30_000);
    }
    assert!(!app.row.blocks_interaction(), "input resumes after settle");
}

#[test]
fn hide_mode_double_click_move_cancel_resumes_input_immediately() {
    let mut app = app("move-double-hide-exit");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1_000.0);
    app.tick(1_000);
    app.run_step_action("overflow", 3, 1_000);
    let t = settle_move_entry(&mut app, 1_000);
    let (x, y) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 40,
    );
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        t + 80,
    );
    assert!(!app.row.is_move_mode(), "double-click cancels move");
    assert!(
        !app.row.is_overflow_transitioning(),
        "hide exit has no animation"
    );
    assert!(!app.row.blocks_interaction(), "hide exit stays interactive");
}

#[test]
fn double_click_move_cancel_after_drag_blocks_until_rebuild_transition_settles() {
    for (mode, position) in [
        (OverflowMode::Show, "bottom-middle"),
        (OverflowMode::Auto, "bottom-right"),
    ] {
        let mut app = app(&format!("move-double-rebuild-{mode:?}"));
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(mode);
        app.commit_position(position);
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1_000.0);
        app.tick(1_000);
        app.run_step_action("overflow", 3, 1_000);
        let mut t = settle_move_entry(&mut app, 1_000);
        let (x, y) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            t,
        );
        send_pointer(&mut app, PointerKind::Motion, x, y - 700.0, t + 50);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y - 700.0,
            t + 100,
        );
        let snap = app.row.move_snap_pos().expect("snap target").to_string();
        let fly_end = t + 100 + app.typed_config.timing.move_snap.ceil() as u64 + 5;
        app.tick(fly_end);
        t = fly_end + 100;
        let (nx, ny) = point_for(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            nx,
            ny,
            t,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            nx,
            ny,
            t + 50,
        );
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            nx,
            ny,
            t + 100,
        );
        assert!(!app.row.is_move_mode(), "{mode:?}: double-click exits move");
        assert_eq!(app.row.geometry().position, snap);
        assert!(
            app.row.is_overflow_transitioning(),
            "{mode:?}: return transition runs"
        );
        assert!(
            app.row.blocks_interaction(),
            "{mode:?}: rebuild exit blocks interaction"
        );
    }
}

#[test]
fn hide_mode_move_entry_and_exit_skip_mode_transition() {
    let mut app = app("move-hide-direct");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.tick(1_000);
    app.run_step_action("overflow", 3, 1_000);
    assert!(app.row.is_move_mode());
    assert!(!app.row.is_overflow_transitioning());
    assert!(app.pending_move_entry.is_none());
    app.commit_move_cancel(1_100.0, InputSource::Pointer, Some((0.5, 0.5)));
    assert!(!app.row.is_move_mode());
    assert!(!app.row.is_overflow_transitioning());
    assert_eq!(app.row.mode(), OverflowMode::Hide);
}

#[test]
fn move_exit_routes_the_current_cursor_through_normal_capture() {
    let mut app = app("move-cursor-resume");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.tick(1_000);
    app.run_step_action("overflow", 3, 1_000);
    assert!(app.row.is_move_mode());
    let (x, y) = point_for(&app, "overflow");
    send_pointer(&mut app, PointerKind::Motion, x, y, 1_010);
    assert!(app.cursor_screen.is_some());
    app.cancel_move_mode(1_100);
    assert!(!app.row.is_move_mode());
    assert!(!app.row.blocks_interaction());
    assert_eq!(app.router.hover_target.as_deref(), Some("overflow"));
    assert!(app.row.is_overflow_panel_open());
    assert!(app.live.panel_open("overflow"));
}

#[test]
fn output_rotation_during_move_mode_resets_drag_offsets() {
    let mut app = app("move-output-rotate");
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Normal,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        100,
    );
    app.run_step_action("overflow", 3, 200);
    let t = settle_move_entry(&mut app, 200);
    assert!(app.row.is_move_mode());
    app.row.set_free_margins(120.0, 80.0);
    app.move_pointer_down = true;
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Rotate90,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        t + 100,
    );
    assert!(app.row.is_move_mode());
    assert_eq!(app.row.geometry().position, "top-right");
    assert_ne!(app.row.free_margins(), (120.0, 80.0));
    assert!(!app.move_pointer_down);
    assert_eq!(app.screen_size, (900.0, 1440.0));
}

#[test]
fn output_selection_prefers_origin_output_and_falls_back_after_removal() {
    let mut app = app("output-select");
    let external = OutputInfo {
        id: OutputId(2),
        x: 1920,
        y: 0,
        mode_width: 2560,
        mode_height: 1440,
        scale: 1,
        ..OutputInfo::default()
    };
    let laptop = OutputInfo {
        id: OutputId(5),
        x: 0,
        y: 0,
        mode_width: 1920,
        mode_height: 1200,
        scale: 1,
        ..OutputInfo::default()
    };
    app.apply_outputs(&[external.clone(), laptop.clone()]);
    assert_eq!(app.selected_output, Some(OutputId(5)));
    assert_eq!(app.screen_size, (1920.0, 1200.0));
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: laptop,
            change: tinshell_app::event::OutputChange::Removed,
        }),
        10,
    );
    assert_eq!(app.selected_output, Some(OutputId(2)));
    assert_eq!(app.screen_size, (2560.0, 1440.0));
}

#[test]
fn logical_output_size_handles_fractional_scale_and_ignores_physical_mm_fallback() {
    let info = OutputInfo {
        mode_width: 2880,
        mode_height: 1800,
        scale: 2,
        transform: OutputTransform::Rotate90,
        ..OutputInfo::default()
    };
    assert_eq!(logical_output_size(&info), Some((900.0, 1440.0)));
    assert_eq!(
        logical_output_size_at_scale(&info, 1.5),
        Some((1200.0, 1920.0))
    );
    let millimetres_only = OutputInfo {
        physical_width: 344,
        physical_height: 194,
        ..OutputInfo::default()
    };
    assert_eq!(logical_output_size(&millimetres_only), None);
    for transform in [
        OutputTransform::Normal,
        OutputTransform::Rotate180,
        OutputTransform::Flipped,
        OutputTransform::Flipped180,
    ] {
        let info = OutputInfo {
            mode_width: 2880,
            mode_height: 1800,
            scale: 2,
            transform,
            ..OutputInfo::default()
        };
        assert_eq!(logical_output_size(&info), Some((1440.0, 900.0)));
    }
    let stale_transform = OutputInfo {
        mode_width: 2880,
        mode_height: 1800,
        scale: 2,
        transform: OutputTransform::Normal,
        logical_width: Some(900.0),
        logical_height: Some(1440.0),
        ..OutputInfo::default()
    };
    assert_eq!(
        logical_output_size(&stale_transform),
        Some((900.0, 1440.0)),
        "xdg logical size wins over stale wl_output transform"
    );
    let fractional = OutputInfo {
        mode_width: 2880,
        mode_height: 1800,
        scale: 2,
        transform: OutputTransform::Rotate90,
        logical_width: Some(1200.0),
        logical_height: Some(1920.0),
        ..OutputInfo::default()
    };
    assert_eq!(logical_output_size(&fractional), Some((1200.0, 1920.0)));
}

#[test]
fn live_soft_rotation_uses_xdg_logical_size_with_stale_transform() {
    let mut app = app("soft-portrait-rotation");
    app.apply_overflow_mode(crate::state::OverflowMode::Show);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Normal,
                logical_width: Some(1440.0),
                logical_height: Some(900.0),
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        1_000,
    );
    assert_eq!(app.screen_size, (1440.0, 900.0));
    let landscape = layer_bounds(&app.layer_specs()[0], 1440.0, 900.0);

    // Hyprland soft monitor-rule transform updates keep wl_output.transform
    // stale at Normal while zxdg_output_v1 reports the rotated logical size.
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Normal,
                logical_width: Some(900.0),
                logical_height: Some(1440.0),
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        2_000,
    );
    assert_eq!(app.screen_size, (900.0, 1440.0));
    assert_eq!(app.row.screen_size(), (900.0, 1440.0));
    assert_eq!(app.row.geometry().position, "top-right");
    assert_eq!(app.state.position(), "top-right");
    let portrait = layer_bounds(&app.layer_specs()[0], 900.0, 1440.0);
    assert!(
        portrait.0 >= 0.0
            && portrait.1 >= 0.0
            && portrait.0 + portrait.2 <= 900.0 + 0.001
            && portrait.1 + portrait.3 <= 1440.0 + 0.001,
        "portrait pill {portrait:?}"
    );
    assert_ne!(portrait.0, landscape.0);
    let region = app
        .router
        .capture_region(&app.row, &app.typed_config)
        .extents()
        .expect("portrait capture region");
    assert!(f64::from(region.x) >= 0.0 && f64::from(region.y) >= 0.0);
    assert!(f64::from(region.x) + f64::from(region.width) <= portrait.2 + 0.001);
    assert!(f64::from(region.y) + f64::from(region.height) <= portrait.3 + 0.001);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert!(
        bindings[0]
            .input_region
            .as_ref()
            .is_some_and(|region| !region.is_empty())
    );

    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Normal,
                logical_width: Some(1440.0),
                logical_height: Some(900.0),
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        3_000,
    );
    assert_eq!(app.screen_size, (1440.0, 900.0));
    let restored = layer_bounds(&app.layer_specs()[0], 1440.0, 900.0);
    assert_eq!(restored, landscape);
    assert_eq!(app.state.position(), "top-right");
}

#[test]
fn rotated_and_flipped_portrait_outputs_keep_dock_menu_and_overlay_on_screen() {
    let transforms = [
        OutputTransform::Rotate90,
        OutputTransform::Rotate270,
        OutputTransform::Flipped90,
        OutputTransform::Flipped270,
    ];
    let mut app = app("portrait-outputs");
    let mut now = 1_000u64;
    for transform in transforms {
        app.handle_runtime_event(
            RuntimeEvent::Output(OutputEvent {
                output: OutputInfo {
                    id: OutputId(1),
                    x: 0,
                    y: 0,
                    mode_width: 2880,
                    mode_height: 1800,
                    scale: 2,
                    transform,
                    ..OutputInfo::default()
                },
                change: Default::default(),
            }),
            now,
        );
        assert_eq!(app.screen_size, (900.0, 1440.0));
        assert_eq!(app.row.screen_size(), (900.0, 1440.0));
        let icon = app.typed_config.layout.icon_size;
        for position in crate::layout::POSITIONS {
            for mode in [
                crate::state::OverflowMode::Auto,
                crate::state::OverflowMode::Show,
                crate::state::OverflowMode::Hide,
            ] {
                now += 1_000;
                app.apply_overflow_mode(mode);
                app.commit_position(position);
                app.sync_model_visibility();
                app.tick(now);
                assert_eq!(app.row.geometry().position, position);
                assert_eq!(app.state.position(), position);
                let geometry = app.row.geometry();
                let screen_len = match geometry.row_axis {
                    crate::layout::Axis::X => 900.0,
                    crate::layout::Axis::Y => 1440.0,
                };
                for entry in app.row.entries() {
                    assert!(
                        entry.slot >= -0.001 && entry.slot + icon <= screen_len + 0.001,
                        "{position} {mode:?} {} slot {} outside {screen_len}",
                        entry.name,
                        entry.slot
                    );
                }
                let specs = app.layer_specs();
                let (x, y, width, height) = layer_bounds(&specs[0], 900.0, 1440.0);
                assert!(
                    x >= 0.0
                        && y >= 0.0
                        && x + width <= 900.0 + 0.001
                        && y + height <= 1440.0 + 0.001,
                    "{transform:?} {position} {mode:?} pill ({x},{y},{width},{height})"
                );
                assert_eq!(
                    specs[0].wire_size(),
                    match geometry.grow_axis {
                        crate::layout::Axis::Y => (app.router.band_len.round() as u32, 140),
                        crate::layout::Axis::X => (140, app.router.band_len.round() as u32),
                    }
                );
                let region = app
                    .router
                    .capture_region(&app.row, &app.typed_config)
                    .extents()
                    .expect("visible capture region");
                let local_x = f64::from(region.x);
                let local_y = f64::from(region.y);
                let local_w = f64::from(region.width);
                let local_h = f64::from(region.height);
                assert!(
                    local_x >= 0.0
                        && local_y >= 0.0
                        && local_x + local_w <= width + 0.001
                        && local_y + local_h <= height + 0.001,
                    "{transform:?} {position} {mode:?} capture ({local_x},{local_y},{local_w},{local_h}) in ({width},{height})"
                );
                assert!(
                    x + local_x + local_w <= 900.0 + 0.001
                        && y + local_y + local_h <= 1440.0 + 0.001
                );
                let bindings = <DockApp as WindowApplication>::window_bindings(&app);
                assert!(
                    bindings[0]
                        .input_region
                        .as_ref()
                        .is_some_and(|region| !region.is_empty())
                );
            }
        }

        app.menus.open = Some(MenuKind::Wifi);
        app.sync_open_menu_panel();
        let specs = app.layer_specs();
        let (mx, my, mw, mh) = layer_bounds(&specs[1], 900.0, 1440.0);
        assert!(
            mx >= 0.0 && my >= 0.0 && mx + mw <= 900.0 && my + mh <= 1440.0,
            "{transform:?} menu ({mx},{my},{mw},{mh})"
        );
        app.menus.open = Some(MenuKind::ScreengrabCapture);
        let specs = app.layer_specs();
        let (ox, oy, ow, oh) = layer_bounds(&specs[1], 900.0, 1440.0);
        assert!(
            ox >= 0.0 && oy >= 0.0 && ox + ow <= 900.0 && oy + oh <= 1440.0,
            "{transform:?} overlay ({ox},{oy},{ow},{oh})"
        );
        let bindings = <DockApp as WindowApplication>::window_bindings(&app);
        assert!(
            bindings[1]
                .input_region
                .as_ref()
                .is_some_and(|region| !region.is_empty())
        );
        app.menus.close();
    }
    let fractional = OutputInfo {
        mode_width: 2880,
        mode_height: 1800,
        scale: 2,
        transform: OutputTransform::Rotate90,
        ..OutputInfo::default()
    };
    let (fw, fh) = logical_output_size_at_scale(&fractional, 1.5).unwrap();
    assert_eq!((fw, fh), (1200.0, 1920.0));
    app.set_screen_size(fw, fh);
    app.commit_position("right-bottom");
    app.sync_model_visibility();
    app.tick(now + 1_000);
    let (x, y, width, height) = layer_bounds(&app.layer_specs()[0], fw, fh);
    assert!(
        x >= 0.0 && y >= 0.0 && x + width <= fw + 0.001 && y + height <= fh + 0.001,
        "fractional right-bottom ({x},{y},{width},{height}) in {fw}x{fh}"
    );
}

#[test]
fn live_rotation_during_overflow_reveal_reflows_entries_inside_portrait_output() {
    let mut app = app("rotate-reveal");
    app.apply_overflow_mode(crate::state::OverflowMode::Auto);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Normal,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        1_000,
    );
    app.tick(1_000);
    let icon = app.typed_config.layout.icon_size;
    assert!(app.row.begin_reveal(1_100.0));
    if let Some((start, end)) = app.row.revealed_band(icon) {
        app.router.provision_band(start, end, 1_100.0);
    }
    app.tick(1_150);
    app.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Rotate270,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        1_200,
    );
    app.tick(1_500);
    assert_eq!(app.screen_size, (900.0, 1440.0));
    assert_eq!(app.row.geometry().position, "top-right");
    assert_eq!(app.state.position(), "top-right");
    for entry in app.row.entries() {
        if entry.hidden {
            continue;
        }
        assert!(
            entry.slot >= -0.001 && entry.slot + icon <= 900.0 + 0.001,
            "{} slot {} outside rotated width",
            entry.name,
            entry.slot
        );
    }
    let (x, y, width, height) = layer_bounds(&app.layer_specs()[0], 900.0, 1440.0);
    assert!(x >= 0.0 && y >= 0.0 && x + width <= 900.0 + 0.001 && y + height <= 1440.0 + 0.001);
}

#[test]
fn move_exit_paths_restore_overflow_clock() {
    let mut app = move_clock_app("move-touch-drag-exit");
    let (x, y) = point_for(&app, "overflow");
    let up = touch_drag_overflow(&mut app, x, y, 1_800);
    let snap_pos = app.row.move_snap_pos().expect("snap target").to_string();
    assert_ne!(snap_pos, "bottom-middle", "touch drag changed placement");
    let fly_end = up + app.typed_config.timing.move_snap.ceil() as u64 + 5;
    app.tick_with_clock(fly_end, Some(DialTime::fixed(8, 9, 12)));
    assert!(app.row.is_move_mode());
    let press_at = fly_end + 10;
    send_touch(&mut app, TouchPhase::Down, x, y, press_at);
    send_touch(&mut app, TouchPhase::Up, x, y, press_at + 40);
    send_touch(&mut app, TouchPhase::Down, x, y, press_at + 80);
    assert!(!app.row.is_move_mode(), "touch drag-drop commit exits");
    assert_eq!(app.state.position(), app.row.geometry().position);
    assert_eq!(app.row.geometry().position, snap_pos);
    assert_overflow_clock_crossfades_and_stays(&mut app, press_at + 80, "touch drag-drop commit");

    let mut app = move_clock_app("move-touch-cancel-clock");
    let (x, y) = point_for(&app, "overflow");
    send_touch(&mut app, TouchPhase::Down, x, y, 1_800);
    send_touch(&mut app, TouchPhase::Up, x, y, 1_840);
    send_touch(&mut app, TouchPhase::Down, x, y, 1_880);
    assert!(!app.row.is_move_mode(), "touch double press cancels");
    assert_eq!(app.state.position(), "bottom-middle");
    assert_overflow_clock_crossfades_and_stays(&mut app, 1_880, "touch double-press cancel");

    let mut app = move_clock_app("move-touch-timeout-clock");
    let (x, y) = point_for(&app, "overflow");
    let up = touch_drag_overflow(&mut app, x, y, 1_800);
    let snap_pos = app.row.move_snap_pos().expect("snap target").to_string();
    let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
    let completion = up + timeout + 1;
    app.tick_with_clock(completion, Some(DialTime::fixed(8, 9, 20)));
    assert!(!app.row.is_move_mode(), "timeout exits move mode");
    assert_eq!(app.row.geometry().position, snap_pos);
    assert_eq!(app.state.position(), snap_pos);
    assert_overflow_clock_crossfades_and_stays(&mut app, completion, "timeout after touch drag");

    let mut app = move_clock_app("move-escape-clock");
    app.handle_window_event(
        &WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff1b),
            utf8: None,
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
        1_800,
    );
    assert!(!app.row.is_move_mode(), "escape cancels move mode");
    assert_overflow_clock_crossfades_and_stays(&mut app, 1_800, "escape cancel");

    let mut app = move_clock_app("move-mode-toggle-clock");
    app.apply_overflow_mode(crate::state::OverflowMode::Auto);
    assert!(!app.row.is_move_mode(), "mode toggle exits move mode");
    assert_overflow_clock_crossfades_and_stays(&mut app, 1_700, "mode toggle");
}

#[test]
fn hide_mode_move_exit_paths_restore_clock_and_pointer_behavior() {
    let mut app = move_clock_app_with_mode("hide-move-timeout", OverflowMode::Hide);
    let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
    let completion = 1_000 + timeout;
    app.tick_with_clock(completion, Some(DialTime::fixed(8, 9, 20)));
    assert!(!app.row.is_move_mode(), "hide timeout exits move mode");
    assert_overflow_clock_crossfades_and_stays(&mut app, completion, "hide timeout");
    assert!(app.router.last_pointer.is_none());
    assert!(app.router.hover_target.is_none());
    assert!(!app.row.is_revealed());
    assert!(!app.row.is_overflow_panel_open());

    let mut app = move_clock_app_with_mode("hide-pointer-over", OverflowMode::Hide);
    let (x, y) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        1_800,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        1_840,
    );
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        1_880,
    );
    assert!(!app.row.is_move_mode(), "pointer cancel exits move mode");
    assert_eq!(app.router.last_pointer, Some(point_for(&app, "overflow")));
    assert_eq!(app.router.hover_target.as_deref(), Some("overflow"));
    assert!(
        app.row.is_overflow_panel_open(),
        "pointer cancel over overflow opens the panel"
    );
    assert!(
        app.row.is_revealed(),
        "pointer cancel over overflow reveals hidden applets"
    );
    assert!(app.live.panel_open("overflow"));
    assert!(!app.live.is_closing("overflow"));
    assert!(app.clock.panel_toggled);
    assert!(app.clock.cursor_in_overflow);
    assert!(app.row.entry("overflow").unwrap().panel_open);
    assert!(
        app.clock.fade <= 0.01,
        "pointer cancel must not force clock while cursor opens overflow: {}",
        app.clock.fade
    );

    let mut app = move_clock_app_with_mode("hide-pointer-elsewhere", OverflowMode::Hide);
    app.commit_move_cancel(1_880.0, InputSource::Pointer, Some((0.5, 0.5)));
    assert!(!app.row.is_move_mode());
    assert!(app.router.last_pointer.is_some());
    assert!(app.router.hover_target.is_none());
    assert!(!app.row.is_overflow_panel_open());
    assert!(!app.row.is_revealed());
    assert_overflow_clock_crossfades_and_stays(&mut app, 1_880, "hide pointer elsewhere");

    let mut app = move_clock_app_with_mode("hide-touch-cancel", OverflowMode::Hide);
    let (x, y) = point_for(&app, "overflow");
    send_touch(&mut app, TouchPhase::Down, x, y, 1_800);
    send_touch(&mut app, TouchPhase::Up, x, y, 1_840);
    send_touch(&mut app, TouchPhase::Down, x, y, 1_880);
    assert!(!app.row.is_move_mode(), "touch cancel exits move mode");
    assert_overflow_clock_crossfades_and_stays(&mut app, 1_880, "hide touch cancel");
    assert!(app.router.last_pointer.is_none());
    assert!(app.router.hover_target.is_none());

    let mut app = move_clock_app_with_mode("hide-touch-drag", OverflowMode::Hide);
    let (x, y) = point_for(&app, "overflow");
    let up = touch_drag_overflow(&mut app, x, y, 1_800);
    let snap_pos = app.row.move_snap_pos().expect("snap target").to_string();
    let fly_end = up + app.typed_config.timing.move_snap.ceil() as u64 + 5;
    app.tick_with_clock(fly_end, Some(DialTime::fixed(8, 9, 12)));
    assert!(app.row.is_move_mode());
    let press_at = fly_end + 10;
    send_touch(&mut app, TouchPhase::Down, x, y, press_at);
    send_touch(&mut app, TouchPhase::Up, x, y, press_at + 40);
    send_touch(&mut app, TouchPhase::Down, x, y, press_at + 80);
    assert!(!app.row.is_move_mode(), "touch drag-drop commit exits");
    assert_eq!(app.state.position(), app.row.geometry().position);
    assert_eq!(app.row.geometry().position, snap_pos);
    assert_overflow_clock_crossfades_and_stays(
        &mut app,
        press_at + 80,
        "hide touch drag-drop commit",
    );
    assert!(app.router.last_pointer.is_none());
    assert!(app.router.hover_target.is_none());
}

#[test]
fn pointer_corner_trajectories_open_applets_repeatedly() {
    let mut app = volume_app("corner-trajectories");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.tick(1_000);
    let mut now = 1_100u64;
    for cycle in 0..3 {
        for name in ["wifi", "bluetooth"] {
            for corner in 0..4 {
                let corner_pt = applet_corner(&app, name, corner);
                send_pointer(&mut app, PointerKind::Enter, corner_pt.0, corner_pt.1, now);
                if cycle == 0 && corner == 2 {
                    send_pointer(
                        &mut app,
                        PointerKind::Press(PRIMARY_POINTER_BUTTON),
                        corner_pt.0,
                        corner_pt.1,
                        now + 2,
                    );
                    send_pointer(
                        &mut app,
                        PointerKind::Release(PRIMARY_POINTER_BUTTON),
                        corner_pt.0,
                        corner_pt.1,
                        now + 4,
                    );
                    assert_eq!(
                        app.panel_hub.current(),
                        None,
                        "corner press must stay a no-op"
                    );
                }
                let center = point_for(&app, name);
                send_pointer(&mut app, PointerKind::Motion, center.0, center.1, now + 8);
                assert_eq!(
                    app.panel_hub.current(),
                    Some(name),
                    "cycle {cycle} {name} corner {corner} did not open"
                );
                assert!(app.row.entry(name).unwrap().panel_open);
                now += 20;
                now = settle_panel_closed(&mut app, name, now);
            }
        }
        let corner = applet_corner(&app, "wifi", 3);
        let (bx, by) = point_for(&app, "bluetooth");
        send_pointer(&mut app, PointerKind::Enter, corner.0, corner.1, now);
        send_pointer(&mut app, PointerKind::Motion, bx, by, now + 8);
        assert_eq!(
            app.panel_hub.current(),
            Some("bluetooth"),
            "cycle {cycle}: corner to neighboring disc did not open"
        );
        now += 20;
        now = settle_panel_closed(&mut app, "bluetooth", now);
    }
}

#[test]
fn hover_motion_reopens_after_menu_close_cycles() {
    let mut app = volume_app("menu-close-hover");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.tick(1_000);
    let mut now = 1_100u64;
    for cycle in 0..3 {
        pointer_enter(&mut app, "wifi", now);
        app.tick(now + 300);
        now += 320;
        assert_eq!(app.panel_hub.current(), Some("wifi"));
        app.run_step_action("wifi", 3, now);
        assert!(app.menus.open.is_some());
        now += 20;
        app.close_menu(now);
        assert!(app.menus.open.is_none());
        assert!(app.live.panel.closing);
        let center = point_for(&app, "wifi");
        send_pointer(&mut app, PointerKind::Motion, center.0, center.1, now + 8);
        assert_eq!(
            app.panel_hub.current(),
            Some("wifi"),
            "cycle {cycle}: menu close motion did not reopen wifi"
        );
        assert!(
            !app.live.panel.closing,
            "cycle {cycle}: menu close was not cancelled"
        );
        app.tick(now + 350);
        assert_eq!(app.panel_hub.current(), Some("wifi"));
        now += 360;
        now = settle_panel_closed(&mut app, "wifi", now);
    }
}

#[test]
fn hover_corner_entry_reopens_through_closing_timings() {
    for delay in [0u64, 150, 280, 340] {
        let mut app = volume_app(&format!("panel-close-timing-{delay}"));
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.tick(1_000);
        let mut now = 1_100u64;
        for cycle in 0..2 {
            pointer_enter(&mut app, "wifi", now);
            app.tick(now + 300);
            now += 320;
            assert_eq!(app.panel_hub.current(), Some("wifi"));
            let close_start = now;
            app.begin_close_open_panel(close_start as f64);
            assert!(app.live.panel.closing);
            pointer_leave(&mut app, close_start);
            if delay < 300 {
                let t = close_start + delay;
                enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "panel close delay {delay} cycle {cycle}"
                );
                assert!(
                    !app.live.panel.closing,
                    "close not cancelled at delay {delay}"
                );
                assert!(app.row.entry("wifi").unwrap().panel_open);
                app.tick(t + 350);
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                now = t + 360;
            } else {
                app.tick(close_start + 320);
                assert_eq!(app.panel_hub.current(), None);
                assert!(!app.row.entry("wifi").unwrap().panel_open);
                let t = close_start + 330;
                enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "just-after panel close delay {delay} cycle {cycle}"
                );
                app.tick(t + 350);
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                now = t + 360;
            }
            now = settle_panel_closed(&mut app, "wifi", now);
        }
    }

    for delay in [0u64, 110, 210, 540] {
        let mut app = volume_app(&format!("leave-grace-timing-{delay}"));
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.tick(1_000);
        let mut now = 1_100u64;
        for cycle in 0..2 {
            pointer_enter(&mut app, "wifi", now);
            app.tick(now + 300);
            now += 320;
            assert_eq!(app.panel_hub.current(), Some("wifi"));
            let leave_at = now;
            pointer_leave(&mut app, leave_at);
            if delay < 220 {
                let t = leave_at + delay;
                enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "leave grace delay {delay} cycle {cycle}"
                );
                assert!(!app.live.panel.closing);
                app.tick(leave_at + 220 + 300 + 50);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "leave grace cancel did not stick at delay {delay}"
                );
                now = leave_at + 900;
            } else {
                app.tick(leave_at + 220);
                app.tick(leave_at + 220 + 300 + 20);
                assert_eq!(app.panel_hub.current(), None);
                let t = leave_at + 540;
                enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "just-after leave close delay {delay} cycle {cycle}"
                );
                app.tick(t + 350);
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                now = t + 360;
            }
            now = settle_panel_closed(&mut app, "wifi", now);
        }
    }

    for delay in [0u64, 150, 280, 340] {
        let mut app = volume_app(&format!("panel-switch-timing-{delay}"));
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.tick(1_000);
        let mut now = 1_100u64;
        for cycle in 0..2 {
            pointer_enter(&mut app, "wifi", now);
            app.tick(now + 300);
            now += 320;
            assert_eq!(app.panel_hub.current(), Some("wifi"));
            let switch_at = now;
            app.open_panel_from_route("bluetooth", PanelOrigin::Pointer, switch_at as f64, false);
            assert_eq!(app.panel_hub.current(), Some("bluetooth"));
            assert!(app.live.is_closing("wifi"));
            pointer_leave(&mut app, switch_at);
            if delay < 300 {
                let t = switch_at + delay;
                enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "panel switch delay {delay} cycle {cycle}"
                );
                assert!(
                    !app.live.is_closing("wifi"),
                    "switched-away panel close not cancelled at delay {delay}"
                );
                app.tick(t + 350);
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                now = t + 360;
            } else {
                app.tick(switch_at + 320);
                assert_eq!(app.panel_hub.current(), Some("bluetooth"));
                assert!(!app.live.is_closing("wifi"));
                let t = switch_at + 340;
                enter_from_corner_into_disc(&mut app, "wifi", cycle % 4, t);
                assert_eq!(
                    app.panel_hub.current(),
                    Some("wifi"),
                    "just-after panel switch delay {delay} cycle {cycle}"
                );
                app.tick(t + 350);
                assert_eq!(app.panel_hub.current(), Some("wifi"));
                now = t + 360;
            }
            now = settle_panel_closed(&mut app, "wifi", now);
        }
    }
}

#[test]
fn hover_corner_entry_reopens_overflow_through_collapse_and_move_exit() {
    let collapse_ms = (crate::config::DockConfig::default().timing.appear_anim
        * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR) as u64;
    for delay in [
        0u64,
        collapse_ms,
        2 * collapse_ms - 20,
        2 * collapse_ms + 20,
    ] {
        let mut app = overflow_dock_app(
            &format!("overflow-collapse-timing-{delay}"),
            "bottom-middle",
            OverflowMode::Auto,
        );
        app.typed_config.timing.overflow_idle = 50.0;
        app.row.sync_config(app.typed_config.clone());
        let settled_at = 1_100 + collapse_ms;
        pointer_enter(&mut app, "overflow", 1_100);
        app.tick(settled_at);
        assert!(app.row.is_overflow_panel_open());
        assert!(app.row.is_revealed());
        assert!(!app.row.is_revealing());
        pointer_leave(&mut app, settled_at + 100);
        app.tick(settled_at + 320);
        app.tick(settled_at + 660);
        assert!(!app.row.is_overflow_panel_open());
        let collapse_at = settled_at + 740;
        app.tick(collapse_at);
        assert!(
            app.row.is_revealing(),
            "delay {delay}: collapse did not start"
        );
        assert!(!app.row.is_revealed());
        if delay < 2 * collapse_ms {
            let t = collapse_at + delay;
            enter_from_corner_into_disc(&mut app, "overflow", 0, t);
            assert!(
                app.row.is_overflow_panel_open(),
                "overflow collapse delay {delay}: panel did not reopen"
            );
            assert!(
                app.row.is_revealed(),
                "overflow collapse delay {delay}: reveal did not reopen"
            );
            assert!(app.live.panel_open("overflow"));
            app.tick(t + 500);
            assert!(app.row.is_overflow_panel_open());
            assert!(app.row.is_revealed());
        } else {
            app.tick(collapse_at + 2 * collapse_ms + 20);
            assert!(!app.row.is_revealing());
            assert!(!app.row.is_revealed());
            let t = collapse_at + 2 * collapse_ms + 40;
            enter_from_corner_into_disc(&mut app, "overflow", 0, t);
            assert!(
                app.row.is_overflow_panel_open(),
                "just-after overflow collapse did not reopen"
            );
            assert!(app.row.is_revealed());
            app.tick(t + 500);
            assert!(app.row.is_overflow_panel_open());
            assert!(app.row.is_revealed());
        }
    }

    let mut app = move_clock_app_with_mode("move-corner-reopen", OverflowMode::Hide);
    let corner = applet_corner(&app, "overflow", 0);
    app.commit_move_cancel(1_880.0, InputSource::Pointer, Some(corner));
    assert!(!app.row.is_move_mode());
    assert!(app.router.last_pointer.is_some());
    assert!(app.router.hover_target.is_none());
    assert!(!app.row.is_overflow_panel_open());
    assert!(app.clock.fade < 0.01);
    let center = point_for(&app, "overflow");
    send_pointer(&mut app, PointerKind::Motion, center.0, center.1, 1_900);
    assert!(
        app.row.is_overflow_panel_open(),
        "motion from move-exit corner into overflow disc did not open"
    );
    assert!(app.row.is_revealed());
    assert_eq!(app.router.last_pointer, Some(center));
    assert_eq!(app.router.hover_target.as_deref(), Some("overflow"));
}

#[test]
fn move_mode_cancel_and_completion_rearm_the_clock_timeline() {
    let mut app = app("move-clock-rearm");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(crate::state::OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1_000.0);
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
    assert!(app.clock.fade > 0.999);
    app.run_step_action("overflow", 3, 1_000);
    let t = settle_move_entry_with_clock(&mut app, 1_000);
    assert!(app.row.is_move_mode());
    app.tick_with_clock(t, Some(DialTime::fixed(8, 9, 10)));
    app.tick_with_clock(t + 700, Some(DialTime::fixed(8, 9, 11)));
    assert!(app.clock.fade <= 0.001);

    let exit_ms = t + 1_000;
    app.commit_move_cancel(exit_ms as f64, InputSource::Pointer, Some((0.5, 0.5)));
    assert!(!app.row.is_move_mode());
    assert!(app.clock.fade < 0.01);
    assert!(app.next_deadline_ms().is_some());
    app.tick(exit_ms + 17);
    assert!(app.clock.fade > 0.0 && app.clock.fade < 1.0);
    app.tick(exit_ms + app.typed_config.timing.pill_anim.ceil() as u64 + 2);
    assert!(app.clock.fade > 0.999, "pointer cancel fades clock in");
    assert!(!app.clock_timeline.reappear_pending());
    assert_eq!(overflow_clock_fade(&app), 1.0);
    let next = app.next_deadline_ms().expect("clock deadline after cancel");
    assert!(next > exit_ms);

    let start = exit_ms + 1_000;
    app.run_step_action("overflow", 3, start);
    let t2 = settle_move_entry_with_clock(&mut app, start);
    app.tick_with_clock(t2, Some(DialTime::fixed(8, 9, 15)));
    app.tick_with_clock(t2 + 800, Some(DialTime::fixed(8, 9, 16)));
    assert!(app.row.is_move_mode());
    assert!(app.clock.fade <= 0.001);
    let timeout = app.typed_config.timing.move_mode_timeout.ceil() as u64;
    let completion = t2 + timeout + 1;
    app.tick_with_clock(completion, Some(DialTime::fixed(8, 9, 20)));
    assert!(!app.row.is_move_mode());
    assert!(app.clock.fade <= 0.01, "timeout starts the clock crossfade");
    let frame = app.next_deadline_ms().expect("timeout crossfade frame");
    app.tick(frame);
    assert!(
        app.clock.fade > 0.0 && app.clock.fade < 1.0,
        "timeout clock fade progressed: {}",
        app.clock.fade
    );
    app.tick(completion + app.typed_config.timing.pill_anim.ceil() as u64 + 2);
    assert!(app.clock.fade > 0.999);
    assert!(!app.clock_timeline.reappear_pending());
    assert_eq!(overflow_clock_fade(&app), 1.0);
    assert!(app.next_deadline_ms().is_some());
}

#[test]
fn wall_dial_time_applies_the_system_offset() {
    let seconds = 1_767_268_800; // 2026-01-01 12:00:00 UTC
    let offset = i64::from(tinshell_app::localtime::local_offset_seconds(seconds));
    assert_eq!(
        wall_dial_time_at(seconds),
        DialTime::from_local_epoch(seconds, offset)
    );
}

#[test]
fn clock_text_layers_follow_time_changes_while_second_hand_moves() {
    let mut app = app("clock-frozen-text");
    app.tick_with_clock(0, Some(DialTime::fixed(8, 9, 10)));
    let layers = app.clock.text_layers.as_ref().expect("clock text layers");
    assert_eq!(layers[0].lines, vec!["08", "09"]);
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 11)));
    let layers = app.clock.text_layers.as_ref().expect("clock text layers");
    assert_eq!(layers[0].lines, vec!["08", "09"]);
    assert_eq!(app.clock.time.second, 11);
    app.tick_with_clock(60_000, Some(DialTime::fixed(8, 10, 0)));
    let layers = app.clock.text_layers.as_ref().expect("clock text layers");
    assert_eq!(layers[0].lines, vec!["08", "10"]);
    assert_eq!(app.clock.time.hh, "08");
    assert_eq!(app.clock.time.mm, "10");
    assert_eq!(
        layers.len(),
        1,
        "time digit changes adopt without a cross-fade"
    );
}

#[test]
fn clock_and_fade_timers_advance_on_tick_deadlines() {
    let mut app = app("timers");
    app.tick_with_clock(0, Some(DialTime::fixed(8, 9, 10)));
    assert_eq!(app.clock.time.hh, "08");
    assert_eq!(app.clock.time.mm, "09");
    assert_eq!(app.clock.time.second, 10);
    assert_eq!(app.clock_deadline_ms, Some(1000));
    app.tick_with_clock(999, Some(DialTime::fixed(8, 9, 11)));
    assert_eq!(app.clock.time.second, 10);
    app.tick_with_clock(1000, Some(DialTime::fixed(8, 9, 11)));
    assert_eq!(app.clock.time.second, 11);

    app.fade_out(1000.0);
    let deadline = app.next_deadline_ms().expect("fade deadline");
    assert!(deadline <= 1200 && deadline > 1000, "unexpected {deadline}");
    app.tick_with_clock(1200, Some(DialTime::fixed(8, 9, 11)));
    assert_eq!(app.opacity(1200.0), 0.0);
}

fn volume_app(name: &str) -> DockApp {
    let mut app = app(name);
    app.backend = tinshell_applets::Backend::empty();
    app.apply_overflow_mode(OverflowMode::Show);
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app
}

fn set_volume(app: &mut DockApp, volume: f64, muted: bool, kind: SpeakerKind, now_ms: f64) {
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume,
            muted,
            kind,
        },
        now_ms,
    );
}

fn pointer_enter(app: &mut DockApp, name: &str, now_ms: u64) {
    let (x, y) = point_for(app, name);
    let entered_ms = now_ms.saturating_sub(crate::input::ENTER_OPEN_DELAY_MS as u64);
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        entered_ms,
    );
    app.tick(now_ms);
}

fn pointer_leave(app: &mut DockApp, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Leave,
            source: RuntimeInputSource::Pointer,
            x: 0.0,
            y: 0.0,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    );
}

fn applet_corner(app: &DockApp, name: &str, corner: usize) -> (f64, f64) {
    let (cx, cy) = point_for(app, name);
    let offset = app.typed_config.layout.icon_size / 2.0 - 2.0;
    let sx = if corner.is_multiple_of(2) { -1.0 } else { 1.0 };
    let sy = if corner < 2 { -1.0 } else { 1.0 };
    (cx + sx * offset, cy + sy * offset)
}

fn enter_from_corner_into_disc(app: &mut DockApp, name: &str, corner: usize, now_ms: u64) {
    let corner_pt = applet_corner(app, name, corner);
    let center = point_for(app, name);
    send_pointer(app, PointerKind::Enter, corner_pt.0, corner_pt.1, now_ms);
    send_pointer(app, PointerKind::Motion, center.0, center.1, now_ms + 8);
}

fn settle_panel_closed(app: &mut DockApp, name: &str, mut now: u64) -> u64 {
    pointer_leave(app, now);
    let grace = app.typed_config.timing.leave_grace.ceil() as u64;
    let anim = app.typed_config.timing.pill_anim.ceil() as u64;
    app.tick(now + grace);
    now += grace;
    app.tick(now + anim + 20);
    now += anim + 20;
    assert_eq!(app.panel_hub.current(), None, "{name} panel did not close");
    assert!(!app.row.entry(name).unwrap().panel_open);
    now + 30
}

fn open_settled_volume(app: &mut DockApp, volume: f64, kind: SpeakerKind, now_ms: u64) {
    set_volume(app, volume, false, kind, now_ms as f64);
    pointer_enter(app, "volume", now_ms);
    app.tick(now_ms + 150);
    app.tick(now_ms + 300);
    assert_eq!(app.live.panel.growth, 1.0);
    assert_eq!(app.panel_hub.current(), Some("volume"));
}

#[test]
fn hover_enter_opens_volume_immediately_and_grows_linearly() {
    let mut app = volume_app("hover-open");
    set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
    pointer_enter(&mut app, "volume", 1000);
    assert_eq!(app.panel_hub.current(), Some("volume"));
    assert!(app.row.entry("volume").unwrap().panel_open);
    assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
    assert_eq!(app.live.panel.growth, 0.0);
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 34.0);
    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert_eq!(sample.growth, 0.0);
    assert!((sample.ring_fill - 1.0).abs() < 1e-9);
    assert!(
        app.next_deadline_ms()
            .is_some_and(|deadline| deadline <= 1017)
    );

    app.tick(1150);
    assert!((app.live.panel.growth - 0.5).abs() < 1e-9);
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 87.0);
    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert!((sample.value - 100.0).abs() < 1e-9);
    assert!((sample.ring_fill - 0.5).abs() < 0.002);

    app.tick(1300);
    assert_eq!(app.live.panel.growth, 1.0);
    assert!(!app.live.panel.is_animating());
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 140.0);
    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert!(sample.ring_fill < 0.002);
}

#[test]
fn hover_leave_waits_grace_and_closes_with_cubic_ease_in() {
    let mut app = volume_app("leave-close");
    open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
    pointer_leave(&mut app, 2000);
    assert_eq!(app.live.panel.leave_deadline_ms, Some(2220.0));
    assert!(!app.live.panel.closing);
    app.tick(2219);
    assert!(app.panel_hub.is_open());
    assert!(!app.live.panel.closing);

    app.tick(2220);
    assert!(app.live.panel.closing);
    assert_eq!(app.live.panel.growth, 1.0);
    app.tick(2370);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 127.0);
    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert!((sample.ring_fill - (1.0 - 93.0 / 106.0)).abs() < 0.01);

    app.tick(2520);
    assert!(!app.live.panel.closing);
    assert_eq!(app.live.panel.name, None);
    assert!(!app.panel_hub.is_open());
    assert!(!app.row.entry("volume").unwrap().panel_open);
    assert!(!app.live.is_closing("volume"));
}

#[test]
fn reentry_during_grace_and_mid_close_cancels_close_and_reopens() {
    let mut app = volume_app("reentry");
    open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
    pointer_leave(&mut app, 2000);
    assert_eq!(app.live.panel.leave_deadline_ms, Some(2220.0));
    app.tick(2100);
    pointer_enter(&mut app, "volume", 2100);
    assert_eq!(app.live.panel.leave_deadline_ms, None);
    assert!(!app.live.panel.closing);
    assert_eq!(app.live.panel.growth, 1.0);

    pointer_leave(&mut app, 2200);
    app.tick(2420);
    assert!(app.live.panel.closing);
    app.tick(2570);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    pointer_enter(&mut app, "volume", 2570);
    assert_eq!(app.panel_hub.current(), Some("volume"));
    assert!(!app.live.panel.closing);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    app.tick(2589);
    let mid = app.live.panel.growth;
    assert!(mid > 0.875 && mid < 1.0);
    app.tick(2610);
    assert_eq!(app.live.panel.growth, 1.0);
    assert!(!app.live.panel.is_animating());
}

#[test]
fn element_fade_crossfades_ring_and_glyph_over_180ms_ease_out() {
    let mut app = volume_app("fade");
    open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
    set_volume(&mut app, 100.0, true, SpeakerKind::Usb, 4000.0);
    let applet = app.live.applet("volume").unwrap();
    assert!(applet.ring_fade.is_animating());
    assert!(applet.glyph_fade.is_animating());
    assert_eq!(applet.ring_fade.progress(), 0.0);
    let layers = applet.ring_fade.layers();
    assert_eq!(layers.len(), 2);
    assert!((layers[0].1 - 1.0).abs() < 1e-9);
    assert!((layers[1].1 - 0.0).abs() < 1e-9);

    app.tick(4090);
    let applet = app.live.applet("volume").unwrap();
    let progress = applet.ring_fade.progress();
    assert!((progress - 0.875).abs() < 1e-9);
    let layers = applet.ring_fade.layers();
    assert!((layers[0].1 - 0.125).abs() < 1e-9);
    assert!((layers[1].1 - 0.875).abs() < 1e-9);
    let glyph_layers = applet.glyph_fade.layers();
    assert_eq!(glyph_layers[1].0, "\u{eee8}");
    assert!((glyph_layers[1].1 - 0.875).abs() < 1e-9);

    app.tick(4180);
    let applet = app.live.applet("volume").unwrap();
    assert!(!applet.ring_fade.is_animating());
    assert!(!applet.glyph_fade.is_animating());
    assert_eq!(applet.ring_fade.layers().len(), 1);
    assert_eq!(applet.glyph_fade.layers().len(), 1);
}

#[test]
fn backend_value_changes_crossfade_closed_applets_and_return_idle() {
    fn drive_readout(app: &mut DockApp, name: &str, start: u64) -> u64 {
        let mut t = start;
        let mut saw_mid = false;
        let mut saw_readout = false;
        let mut returned = false;
        let hold_end = start + app.typed_config.appearance.clock.transient_hold_ms as u64;
        for _ in 0..400 {
            let next = app.next_deadline_ms().expect("readout deadline");
            t = next.max(t + 1);
            app.tick(t);
            let sample = app
                .samples
                .get(name)
                .and_then(|sample| sample.live.as_ref())
                .expect("live sample");
            if sample.readout_face_alpha > 0.0 && sample.readout_face_alpha < 1.0 {
                saw_mid = true;
            }
            if sample.readout_face_alpha >= 0.999 && sample.glyph_face_alpha <= 0.001 {
                saw_readout = true;
            }
            if t >= hold_end
                && sample.glyph_face_alpha >= 1.0 - 1e-12
                && sample.readout_face_alpha <= 1e-12
            {
                assert!(saw_mid, "{name}: readout crossfade missed mid frame");
                assert!(saw_readout, "{name}: readout never settled");
                returned = true;
                break;
            }
            assert!(t <= hold_end + 2_000, "{name}: readout did not settle");
        }
        assert!(returned, "{name}: glyph never returned");
        let applet = app.live.applet(name).unwrap();
        assert!(applet.readout_until_ms.is_none());
        assert!(
            applet
                .next_deadline_ms(t as f64, &app.typed_config)
                .is_none(),
            "{name}: readout left an idle deadline"
        );
        t
    }

    let mut app = volume_app("keybind-readout");
    set_volume(&mut app, 80.0, false, SpeakerKind::Speaker, 0.0);
    app.apply_brightness_screen(80.0, 0.0);
    app.tick(1_000);
    assert!(
        app.live
            .applet("volume")
            .unwrap()
            .readout_until_ms
            .is_none()
    );
    assert!(
        app.live
            .applet("brightness")
            .unwrap()
            .readout_until_ms
            .is_none()
    );

    set_volume(&mut app, 40.0, false, SpeakerKind::Speaker, 2_000.0);
    app.tick(2_000);
    assert_eq!(
        app.live.applet("volume").unwrap().readout_until_ms,
        Some(4_000.0)
    );
    let next = drive_readout(&mut app, "volume", 2_000);

    let brightness_at = next + 1_000;
    app.apply_brightness_screen(30.0, brightness_at as f64);
    app.tick(brightness_at);
    assert_eq!(
        app.live.applet("brightness").unwrap().readout_until_ms,
        Some(brightness_at as f64 + app.typed_config.appearance.clock.transient_hold_ms)
    );
    drive_readout(&mut app, "brightness", brightness_at);
}

#[test]
fn pointer_drag_display_does_not_arm_closed_readout() {
    for name in ["volume", "brightness"] {
        let (mut app, _calls) = open_control_panel(name, 50.0);
        let (x, y) = continuous_point(&app, name, 70.0);
        send_pointer(&mut app, PointerKind::Motion, x, y, 1_510);
        assert!(app.live.applet(name).unwrap().dragging);
        assert!(app.live.applet(name).unwrap().readout_until_ms.is_none());
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_520,
        );
        assert!(app.live.applet(name).unwrap().readout_until_ms.is_none());
        pointer_leave(&mut app, 1_600);
        app.tick(1_820);
        app.tick(2_200);
        assert!(!app.panel_hub.is_open(), "{name}: panel did not close");
        assert!(app.live.applet(name).unwrap().readout_until_ms.is_none());
    }
}

#[test]
fn closed_value_change_steps_thirty_percent_per_frame_at_framerate() {
    let mut app = volume_app("eased");
    set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
    app.tick(5000);
    assert_eq!(app.live.applet("volume").unwrap().eased.value(), 100.0);
    set_volume(&mut app, 40.0, false, SpeakerKind::Speaker, 5000.0);
    assert_eq!(app.live.applet("volume").unwrap().eased.value(), 100.0);
    app.tick(5016);
    assert_eq!(app.live.applet("volume").unwrap().eased.value(), 100.0);
    app.tick(5017);
    assert!((app.live.applet("volume").unwrap().eased.value() - 82.0).abs() < 1e-6);
    app.tick(5034);
    assert!((app.live.applet("volume").unwrap().eased.value() - 69.4).abs() < 1e-6);
    let mut now = 5034;
    while app.live.applet("volume").unwrap().eased.moving() && now < 6000 {
        now += 17;
        app.tick(now);
    }
    assert_eq!(app.live.applet("volume").unwrap().eased.value(), 40.0);
    assert!(!app.live.applet("volume").unwrap().eased.behind(40.0));
}

#[test]
fn external_change_glides_slider_over_200ms_quad_in_out() {
    let mut app = volume_app("external");
    open_settled_volume(&mut app, 100.0, SpeakerKind::Speaker, 1000);
    set_volume(&mut app, 40.0, false, SpeakerKind::Speaker, 4000.0);
    assert_eq!(app.live.applet("volume").unwrap().display, 100.0);
    app.tick(4050);
    let display = app.live.applet("volume").unwrap().display;
    assert!((display - 92.5).abs() < 1e-6);
    app.tick(4100);
    let display = app.live.applet("volume").unwrap().display;
    assert!((display - 70.0).abs() < 1e-6);
    app.tick(4200);
    let applet = app.live.applet("volume").unwrap();
    assert_eq!(applet.display, 40.0);
    assert_eq!(applet.target, 40.0);
}

#[test]
fn touch_press_opens_volume_and_ignores_pointer_leave() {
    let mut app = volume_app("touch");
    set_volume(&mut app, 72.0, false, SpeakerKind::Speaker, 0.0);
    let (x, y) = point_for(&app, "volume");
    app.handle_window_event(
        &WindowEvent::Touch {
            window: WindowId(1),
            phase: TouchPhase::Down,
            id: 1,
            x,
            y,
        },
        1000,
    );
    assert_eq!(app.panel_hub.current(), Some("volume"));
    assert_eq!(app.panel_hub.origin(), Some(PanelOrigin::Touch));
    assert_eq!(app.live.panel.origin, PanelOrigin::Touch);
    assert_eq!(app.panel_auto_close.timer_delay_ms(), Some(5000.0));
    app.handle_window_event(
        &WindowEvent::Touch {
            window: WindowId(1),
            phase: TouchPhase::Up,
            id: 1,
            x,
            y,
        },
        1_010,
    );
    app.tick(1100);
    assert!((app.live.panel.growth - 100.0 / 300.0).abs() < 0.01);
    pointer_leave(&mut app, 1150);
    assert_eq!(app.live.panel.leave_deadline_ms, None);
    assert!(!app.live.panel.closing);
    assert_eq!(app.panel_hub.current(), Some("volume"));
}

struct MountVolumeDomain;

impl tinshell_applets::domains::Domain for MountVolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }
    fn members(&self) -> &'static [&'static str] {
        &["volumeState", "setVolume", "setMuted"]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        match member {
            "volumeState" => Ok(serde_json::json!({
                "available": true,
                "volume": 42,
                "muted": false,
                "kind": "speaker"
            })),
            _ => Ok(serde_json::Value::Null),
        }
    }
}

struct MountBrightnessDomain;

impl tinshell_applets::domains::Domain for MountBrightnessDomain {
    fn name(&self) -> &'static str {
        "brightness"
    }
    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        match member {
            "brightnessState" => Ok(serde_json::json!({"screen": 55.0})),
            _ => Ok(serde_json::Value::Null),
        }
    }
}

#[test]
fn mount_populates_live_volume_and_brightness_samples() {
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(MountVolumeDomain));
    backend.register_domain(Box::new(MountBrightnessDomain));
    let app = DockApp::mount_with_backend(test_env("live-samples"), &[], backend).unwrap();
    assert!(app.live.applet("volume").is_some());
    assert!(app.live.applet("brightness").is_some());
    for key in ["volume", "brightness"] {
        let sample = app.samples.get(key).expect("live sample");
        assert!(sample.live.is_some(), "{key} sample needs live data");
    }
    let snapshot = app.live_snapshot_all();
    assert!(snapshot.contains("volume reading="));
    assert!(snapshot.contains("brightness reading="));
}

#[test]
fn backend_poll_updates_apply_volume_events_to_live_state() {
    use serde_json::Value;
    use tinshell_applets::{Domain, DomainEvent};
    use tinshell_ipc::applets::AppletError;

    struct VolumeEventDomain {
        events: Vec<DomainEvent>,
    }
    impl Domain for VolumeEventDomain {
        fn name(&self) -> &'static str {
            "volume"
        }
        fn members(&self) -> &'static [&'static str] {
            &["volumeState"]
        }
        fn call(&mut self, _member: &str, _args: &[Value]) -> Result<Value, AppletError> {
            Ok(Value::Null)
        }
        fn take_events(&mut self) -> Vec<DomainEvent> {
            std::mem::take(&mut self.events)
        }
    }

    let mut app = volume_app("poll-updates");
    app.backend.register_domain(Box::new(VolumeEventDomain {
        events: vec![DomainEvent::new(
            "volumeState",
            serde_json::json!({
                "available": true,
                "volume": 55,
                "muted": true,
                "kind": "headset"
            }),
        )],
    }));
    app.tick(500);
    let applet = app.live.applet("volume").unwrap();
    assert_eq!(applet.reading, 55.0);
    assert!(applet.muted);
    assert!(applet.available);
    assert_eq!(applet.kind, "headset");
    assert_eq!(applet.target, 55.0);
    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert!(sample.muted);
    assert_live_value_after_frames(&mut app);
}

fn assert_live_value_after_frames(app: &mut DockApp) {
    let mut now = 500;
    for _ in 0..60 {
        now += 17;
        app.tick(now);
    }
    let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert_eq!(app.live.applet("volume").unwrap().eased.value(), 55.0);
    assert!((sample.value - 55.0).abs() < 1e-9);
}

#[test]
fn brightness_screen_update_reaches_live_sample() {
    let mut app = volume_app("brightness-live");
    app.apply_brightness_screen(44.0, 1000.0);
    assert_eq!(app.live.applet("brightness").unwrap().reading, 44.0);
    let mut now = 1000;
    for _ in 0..80 {
        now += 17;
        app.tick(now);
    }
    let sample = app.samples.get("brightness").unwrap().live.clone().unwrap();
    assert!((sample.value - 44.0).abs() < 1e-9);
}

struct LiveFakeDomain {
    name: &'static str,
    calls: std::sync::Arc<std::sync::Mutex<Vec<(String, String, serde_json::Value)>>>,
}

impl tinshell_applets::domains::Domain for LiveFakeDomain {
    fn name(&self) -> &'static str {
        self.name
    }

    fn members(&self) -> &'static [&'static str] {
        match self.name {
            "workspaces" => &["fetchWorkspaceState", "jumpToWorkspace"],
            "battery" => &[
                "batteryState",
                "chargeThresholdStore.get",
                "chargeThresholdStore.set",
                "pluggedSinceStore.get",
                "pluggedSinceStore.set",
            ],
            "fs" => &["readFileAsync", "writeFileAsync"],
            "tlp" => &["tlpProfile", "tlpProfileColour"],
            "wifi" => &["wifiStatus", "setWifiEnabled", "rescanWifi"],
            "network" => &["netState"],
            "bluetooth" => &[
                "bluetoothStatus",
                "adapterDiscovering",
                "adapterExists",
                "setBluetoothEnabled",
                "bluetoothEnabledStore.get",
                "bluetoothEnabledStore.set",
                "startDiscovery",
                "stopDiscovery",
            ],
            "mpris" => &["mprisState", "playPause", "next", "previous"],
            "power-profile" => &[
                "readProfile",
                "profileStore.get",
                "profileStore.set",
                "writeProfile",
            ],
            "system" => &["systemTick", "gpuColour", "systemUptime", "gpuTelemetry"],
            "cpu" => &["cpuUtilization", "ramUtilization", "cpuTemperature"],
            "tablet" => &["tabletInfo"],
            "power" => &["isInhibitActive"],
            "screengrab" => &["isRecording"],
            _ => &[],
        }
    }

    fn call(
        &mut self,
        member: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        use serde_json::json;
        let arg = args.first().cloned().unwrap_or(serde_json::Value::Null);
        self.calls
            .lock()
            .unwrap()
            .push((self.name.to_string(), member.to_string(), arg.clone()));
        match (self.name, member) {
            ("workspaces", "fetchWorkspaceState") => Ok(json!({"event":[{"active":3}]})),
            ("workspaces", "jumpToWorkspace") => Ok(serde_json::Value::Null),
            ("battery", "batteryState") => Ok(json!({
                "percentage": 55,
                "wattage": 12.5,
                "status": "Discharging"
            })),
            ("battery", "chargeThresholdStore.get") => Ok(serde_json::Value::Null),
            ("battery", "chargeThresholdStore.set") => Ok(json!(true)),
            ("battery", "pluggedSinceStore.get") => Ok(json!(0)),
            ("battery", "pluggedSinceStore.set") => Ok(json!(true)),
            ("fs", "readFileAsync") => Ok(json!("80")),
            ("fs", "writeFileAsync") => Ok(json!(true)),
            ("tlp", "tlpProfile") => Ok(json!("balanced")),
            ("tlp", "tlpProfileColour") => Ok(json!("none")),
            ("wifi", "wifiStatus") => Ok(json!({
                "enabled": true,
                "connected": true,
                "signal": 80,
                "connectivity": "full"
            })),
            ("wifi", "setWifiEnabled") => Ok(json!({"ok": true})),
            ("wifi", "rescanWifi") => Ok(json!({"ok": true})),
            ("network", "netState") => Ok(json!({
                "down": 10, "up": 5, "downRing": 60, "upRing": 10
            })),
            ("bluetooth", "bluetoothStatus") => Ok(json!({
                "enabled": true, "connected": false
            })),
            ("bluetooth", "adapterDiscovering") => Ok(json!(false)),
            ("bluetooth", "adapterExists") => Ok(json!(false)),
            ("mpris", "mprisState") => Ok(json!({"event":[{
                "playing": true,
                "noPlayer": false,
                "positionUs": 1000000,
                "lengthUs": 4000000,
                "player": "spotify",
                "title": "track",
                "artist": "artist",
                "sampledAtUs": 1000
            }]})),
            ("power-profile", "readProfile") => Ok(json!("balanced")),
            ("power-profile", "profileStore.get") => Ok(json!(false)),
            ("power-profile", "profileStore.set") => Ok(json!(true)),
            ("power-profile", "writeProfile") => Ok(json!(true)),
            ("system", "systemTick") => Ok(json!({"gpuStatus": "unknown"})),
            ("system", "gpuColour") => Ok(json!("none")),
            ("system", "systemUptime") => Ok(json!(3600)),
            ("system", "gpuTelemetry") => {
                Ok(json!({"status": null, "usagePct": null, "vramPct": null}))
            }
            ("cpu", "cpuUtilization") => Ok(json!(35.0)),
            ("cpu", "ramUtilization") => Ok(json!(60.0)),
            ("cpu", "cpuTemperature") => Ok(json!(52.0)),
            ("tablet", "tabletInfo") => Ok(json!("override=auto switch=1 tablet=yes")),
            ("power", "isInhibitActive") => Ok(json!(false)),
            ("screengrab", "isRecording") => Ok(json!(false)),
            _ => Ok(serde_json::Value::Null),
        }
    }
}

#[test]
fn live_dock_models_follow_backend_samples_and_panel_selection() {
    use tinshell_applets::Backend;
    let mut app = app("live-models");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut backend = Backend::empty();
    for name in [
        "workspaces",
        "battery",
        "fs",
        "tlp",
        "wifi",
        "network",
        "bluetooth",
        "mpris",
        "power-profile",
        "system",
        "cpu",
        "tablet",
        "power",
        "screengrab",
    ] {
        backend.register_domain(Box::new(LiveFakeDomain {
            name,
            calls: calls.clone(),
        }));
    }
    app.backend = backend;
    app.apply_overflow_mode(OverflowMode::Show);
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.refresh_all_models(1_000);
    app.sync_model_visibility();
    app.refresh_live_samples();

    assert_eq!(app.models.battery.percentage, 55.0);
    assert_eq!(app.models.battery.cap, Some(80.0));
    assert!(app.models.battery.cap_verified);
    assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
    assert!(!app.models.wifi.hidden);
    assert_eq!(app.models.bluetooth.glyph_name(), "bluetoothIdle");
    assert!(!app.models.bluetooth.hidden);
    assert!(app.models.media.playing);
    assert!((app.models.media.progress(1_000.0) - 0.25).abs() < 0.001);
    assert_eq!(app.models.workspaces.active, 3);
    assert!(app.models.tablet);

    for key in [
        "battery",
        "workspaces",
        "performance",
        "media",
        "wifi",
        "bluetooth",
        "screengrab",
        "power",
        "keyboard",
        "lockSession",
        "overflow",
    ] {
        let sample = app
            .samples
            .get(key)
            .unwrap_or_else(|| panic!("live sample missing for {key}"));
        assert!(sample.visual.is_some(), "{key} needs live visual");
    }

    // Workspaces panel: click selects a workspace and commits on release.
    let ws_point = applet_point(&app, "workspaces");
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x: ws_point.0,
            y: ws_point.1,
            modifiers: Default::default(),
            serial: None,
        },
        2_000,
    );
    app.tick_with_clock(2_060, Some(DialTime::fixed(8, 0, 0)));
    app.tick_with_clock(2_300, Some(DialTime::fixed(8, 0, 0)));
    let geometry = app.row.geometry().clone();
    let config = app.typed_config.clone();
    let slot = app.row.entry("workspaces").unwrap().slot - app.router.band_start;
    let ws7_y = crate::panels::value_to_icon_centre_y(&config, &geometry, 60.0, 0.0, 100.0);
    let ws7_x = slot + config.layout.icon_size / 2.0;
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x: ws7_x,
            y: ws7_y,
            modifiers: Default::default(),
            serial: None,
        },
        2_400,
    );
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Release(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x: ws7_x,
            y: ws7_y,
            modifiers: Default::default(),
            serial: None,
        },
        2_450,
    );
    let workspace_calls: Vec<_> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(domain, member, _)| domain == "workspaces" && member == "jumpToWorkspace")
        .cloned()
        .collect();
    assert_eq!(workspace_calls.len(), 1);
    assert_eq!(workspace_calls[0].2, serde_json::json!(7));
    assert_eq!(app.models.workspaces.active, 7);
}

fn rendered_alpha_sum(surface: &mut ImageSurface) -> u64 {
    let data = surface.data().unwrap();
    data.chunks_exact(4).map(|px| u64::from(px[3])).sum()
}

#[test]
fn menu_window_renders_live_content_for_each_menu_kind() {
    let mut app = app("live-menu");
    for kind in [
        MenuKind::Wifi,
        MenuKind::Bluetooth,
        MenuKind::ScreengrabCapture,
        MenuKind::ScreengrabSettings,
    ] {
        app.menus.open = Some(kind);
        app.sync_open_menu_panel();
        let (width, height) = if kind == MenuKind::ScreengrabCapture {
            (142, 40)
        } else {
            menu_extent(&app)
        };
        let mut surface = app
            .render_window("menu", width.max(1), height.max(1), 1.0)
            .unwrap();
        assert!(
            rendered_alpha_sum(&mut surface) > 0,
            "{kind:?} menu painted nothing"
        );
        if kind == MenuKind::ScreengrabCapture {
            assert_eq!((surface.width(), surface.height()), (142, 40));
        }
    }
}

#[test]
fn clock_dial_shows_transient_volume_readout_in_readout_mode() {
    let mut app = app("clock-dial");
    app.apply_overflow_mode(OverflowMode::Hide);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 50.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        1_000.0,
    );
    app.seed_clock_lanes();
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 40.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        2_000.0,
    );
    app.update_clock_readouts(2_000);
    assert_eq!(app.clock.readout.as_deref(), Some("40"));
    let (value, bands) = app.clock.notch.clone().expect("transient notch bands");
    assert!((value - 40.0).abs() < 0.001);
    assert_eq!(bands.len(), 1);
    let expiry = 2_000 + app.typed_config.appearance.clock.transient_hold_ms as u64 + 10;
    app.clock_timeline
        .advance(expiry as f64, false, &app.typed_config);
    app.update_clock_readouts(expiry);
    assert!(app.clock.readout.is_none());
    let (_, bands) = app.clock.notch.clone().expect("battery notch bands");
    assert!(!bands.is_empty());
}

fn applet_point(app: &DockApp, name: &str) -> (f64, f64) {
    let entry = app.row.entry(name).expect("applet entry");
    let icon = app.typed_config.layout.icon_size;
    let slot = entry.slot - app.router.band_start;
    let half = icon / 2.0;
    let geometry = app.row.geometry();
    match geometry.grow_axis {
        crate::layout::Axis::Y => (
            slot + half,
            if geometry.grow_dir < 0 {
                app.typed_config.layout.pill_height - half
            } else {
                half
            },
        ),
        crate::layout::Axis::X => (
            if geometry.grow_dir < 0 {
                app.typed_config.layout.pill_height - half
            } else {
                half
            },
            slot + half,
        ),
    }
}

#[test]
fn service_hooks_open_hover_panel_and_cap_wait() {
    let mut app = app("hooks");
    app.apply_overflow_mode(OverflowMode::Show);
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    let (x, y) = point_for(&app, "wifi");
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        0,
    );
    app.tick(60);
    assert_eq!(app.panel_hub.current(), Some("wifi"));
    let mut service = app.service().unwrap();
    let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
    assert_eq!(service.state.panel_hub.current(), Some("wifi"));
    assert!(service.state.next_deadline_ms().is_some());
}

#[test]
fn clock_notch_eases_same_source_steps_and_readout_digits_follow() {
    let mut app = app("clock-notch-ease");
    app.apply_overflow_mode(OverflowMode::Hide);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 50.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        1_000.0,
    );
    app.seed_clock_lanes();
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 40.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        2_000.0,
    );
    app.update_clock_readouts(2_000);
    let (first, _) = app.clock.notch.clone().expect("transient notch");
    assert!((first - 40.0).abs() < 0.001);
    assert_eq!(app.clock.readout.as_deref(), Some("40"));

    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 45.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        2_016.0,
    );
    app.update_clock_readouts(2_016);
    let (step, _) = app.clock.notch.clone().expect("eased transient notch");
    assert!(step > 40.0 && step < 45.0, "step value {step}");
    assert!(app.clock_smooth_active(2_016));
    let next = app.next_deadline_ms().expect("smooth deadline");
    assert!(next <= 2_016 + 17, "smooth frame deadline {next}");

    let mut last = step;
    let mut now = 2_016;
    for _ in 0..40 {
        now += 17;
        app.update_clock_readouts(now);
        let (value, _) = app.clock.notch.clone().expect("notch");
        assert!(value >= last - 1e-6 && value <= 45.0 + 1e-6);
        last = value;
    }
    assert!((last - 45.0).abs() < 0.001);
    assert_eq!(app.clock.readout.as_deref(), Some("45"));
}

#[test]
fn clock_notch_eases_battery_charge_and_volume_swap_arms_device_colour() {
    let mut battery_app = app("clock-battery-ease");
    battery_app.apply_overflow_mode(OverflowMode::Hide);
    battery_app.models.battery.percentage = 100.0;
    battery_app.seed_clock_lanes();
    battery_app.update_clock_readouts(1_000);
    battery_app.update_clock_readouts(1_016);
    battery_app.models.battery.percentage = 60.0;
    battery_app.update_clock_readouts(1_032);
    let (value, _) = battery_app.clock.notch.clone().expect("battery notch");
    assert!(value > 60.0 && value < 100.0, "battery eased value {value}");

    let mut swap = app("clock-swap");
    swap.apply_overflow_mode(OverflowMode::Hide);
    swap.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 50.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        1_000.0,
    );
    swap.seed_clock_lanes();
    swap.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 30.0,
            muted: false,
            kind: SpeakerKind::Headset,
        },
        2_000.0,
    );
    swap.update_clock_readouts(2_000);
    assert_eq!(swap.clock.readout.as_deref(), Some("30"));
    let transient = swap
        .clock_lanes
        .transient
        .as_ref()
        .expect("device swap transient");
    let headset = swap
        .typed_config
        .appearance
        .ring_colours
        .volume_by_type
        .get("headset")
        .copied()
        .unwrap();
    assert_eq!(transient.colour, headset);
    let (_, bands) = swap.clock.notch.clone().expect("device swap notch");
    assert_eq!(bands.len(), 1);
    assert_eq!(bands[0].colour, headset);
}

#[test]
fn keyboard_step_actions_call_keyboard_domain_when_enabled_and_tablet_active() {
    struct KeyboardDomain {
        calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl tinshell_applets::domains::Domain for KeyboardDomain {
        fn name(&self) -> &'static str {
            "keyboard"
        }
        fn members(&self) -> &'static [&'static str] {
            &["showMode", "enabled", "setShowMode", "layout", "nextLayout"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push(member.to_string());
            match member {
                "enabled" => Ok(serde_json::json!(true)),
                "showMode" => Ok(serde_json::json!("hide")),
                "nextLayout" => Ok(serde_json::json!("thumbs")),
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(KeyboardDomain {
        calls: calls.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    models.keyboard.tablet_active = true;
    let config = crate::config::DockConfig::default();
    let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
        std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
    let home = std::path::Path::new("/tmp");
    crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
        backend: &mut backend,
        models: &mut models,
        config: &config,
        key: "keyboard",
        step: 1,
        now_ms: 100,
        external: &external,
        home,
    });
    assert_eq!(models.keyboard.show_mode, "show");
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "setShowMode")
    );
    crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
        backend: &mut backend,
        models: &mut models,
        config: &config,
        key: "keyboard",
        step: 3,
        now_ms: 100,
        external: &external,
        home,
    });
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "nextLayout")
    );
}

struct MenuFake {
    name: &'static str,
    calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl tinshell_applets::domains::Domain for MenuFake {
    fn name(&self) -> &'static str {
        self.name
    }
    fn members(&self) -> &'static [&'static str] {
        match self.name {
            "wifi" => &[
                "wifiStatus",
                "subscribeWifiStatus",
                "scanWifiNetworks",
                "savedSsidList",
                "connectWifi",
                "disconnectWifi",
                "forgetWifiNetwork",
                "rescanWifi",
            ],
            "network" => &["netState"],
            "bluetooth" => &[
                "bluetoothStatus",
                "subscribeBluetoothStatus",
                "adapterDiscovering",
                "adapterExists",
                "isBluetoothEnabled",
                "listBluetoothDevices",
                "connectDevice",
                "disconnectDevice",
                "removeDevice",
                "pairDevice",
                "registerAgent",
                "unregisterAgent",
                "startDiscovery",
                "stopDiscovery",
            ],
            "screengrab" => &[
                "resolveGeometry",
                "takeStill",
                "startRecording",
                "stopRecording",
                "isRecording",
            ],
            _ => &["renderCapturePath"],
        }
    }
    fn call(
        &mut self,
        member: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        self.calls.lock().unwrap().push(serde_json::json!({
            "domain": self.name,
            "member": member,
            "args": args,
        }));
        match (self.name, member) {
            ("wifi", "wifiStatus") => Ok(serde_json::json!({
                "enabled": true, "connected": true, "signal": 80, "connectivity": "full"
            })),
            ("wifi", "scanWifiNetworks") => {
                let mut networks = vec![serde_json::json!({
                    "ssid": "Home", "signal": 80, "security": "", "inUse": true
                })];
                for index in 0..9 {
                    networks.push(serde_json::json!({
                        "ssid": format!("Cafe{index}"),
                        "signal": 60 - index as i64,
                        "security": "wpa",
                        "inUse": false
                    }));
                }
                Ok(Value::Array(networks))
            }
            ("wifi", "savedSsidList") => Ok(serde_json::json!(["Home", "Cafe0"])),
            ("wifi", "connectWifi") => {
                if args.get(1).and_then(Value::as_str).is_none() {
                    Ok(serde_json::json!({"ok": false, "error": "needs password"}))
                } else {
                    Ok(serde_json::json!({"ok": true}))
                }
            }
            ("wifi", "rescanWifi") | ("wifi", "disconnectWifi") => {
                Ok(serde_json::json!({"ok": true}))
            }
            ("wifi", "forgetWifiNetwork") => Ok(serde_json::json!({"ok": true})),
            ("network", "netState") => Ok(serde_json::json!({"downRing": 60, "upRing": 10})),
            ("bluetooth", "bluetoothStatus") => Ok(serde_json::json!({
                "enabled": true, "connected": false
            })),
            ("bluetooth", "adapterDiscovering") => Ok(serde_json::json!(false)),
            ("bluetooth", "adapterExists") => Ok(serde_json::json!(true)),
            ("bluetooth", "isBluetoothEnabled") => Ok(serde_json::json!(true)),
            ("bluetooth", "listBluetoothDevices") => Ok(serde_json::json!([])),
            ("bluetooth", "registerAgent") | ("bluetooth", "unregisterAgent") => {
                Ok(serde_json::Value::Null)
            }
            ("bluetooth", "connectDevice") | ("bluetooth", "disconnectDevice") => {
                Ok(serde_json::json!({"ok": true}))
            }
            ("bluetooth", "removeDevice") => Ok(serde_json::json!({"ok": true})),
            ("screengrab", "resolveGeometry") => {
                let mode = args.first().and_then(Value::as_str).unwrap_or("");
                if matches!(mode, "fullscreen" | "window" | "select") {
                    Ok(serde_json::json!("0,0 10x10"))
                } else {
                    Ok(Value::Null)
                }
            }
            ("screengrab", "takeStill") => Ok(serde_json::json!(true)),
            ("screengrab", "startRecording") | ("screengrab", "stopRecording") => Ok(Value::Null),
            ("screengrab", "isRecording") => Ok(serde_json::json!(false)),
            ("screengrab-naming", "renderCapturePath") => {
                Ok(serde_json::json!("/tmp/tinshell-menu-capture.png"))
            }
            _ => Ok(serde_json::Value::Null),
        }
    }
}

fn fake_menu_backend(
    calls: &std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
) -> tinshell_applets::Backend {
    let mut backend = tinshell_applets::Backend::empty();
    for name in [
        "wifi",
        "network",
        "bluetooth",
        "screengrab",
        "screengrab-naming",
    ] {
        backend.register_domain(Box::new(MenuFake {
            name,
            calls: calls.clone(),
        }));
    }
    backend
}

fn menu_row_point(app: &DockApp, row: usize) -> (f64, f64) {
    let model = app.live_menu_model().expect("menu model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    (
        panel.x + crate::menu::MENU_PAD + 40.0,
        panel.y
            + crate::menu::MENU_PAD
            + row as f64 * crate::menu::ROW_HEIGHT
            + crate::menu::ROW_HEIGHT / 2.0
            - app.menus.scroll,
    )
}

fn scroll_menu_to_row(app: &mut DockApp, row: usize) {
    let model = app.live_menu_model().expect("menu model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let clip_top = panel.y + crate::menu::MENU_PAD;
    let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
    let content = model.rows.len() as f64 * crate::menu::ROW_HEIGHT;
    let max_scroll = (content - inner_h).max(0.0);
    let target = row as f64 * crate::menu::ROW_HEIGHT;
    app.menus.scroll = target.min(max_scroll);
    app.menus.panel_rect = Some(panel);
    let _ = clip_top;
}

fn menu_press(app: &mut DockApp, x: f64, y: f64, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    );
}

fn menu_release(app: &mut DockApp, x: f64, y: f64, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Release(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    );
}

fn menu_motion(app: &mut DockApp, x: f64, y: f64, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Motion,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    );
}

fn menu_leave(app: &mut DockApp, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Leave,
            source: RuntimeInputSource::Pointer,
            x: 0.0,
            y: 0.0,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    );
}

fn surface_bytes(mut surface: ImageSurface) -> Vec<u8> {
    surface.data().unwrap().to_vec()
}

fn menu_extent(app: &DockApp) -> (u32, u32) {
    let shell = crate::panels::MenuShellGeometry::for_config(&app.typed_config);
    (
        shell.shell_width.round() as u32,
        shell.shell_height.round() as u32,
    )
}

fn render_menu_frame(app: &mut DockApp, scale: f64) -> Vec<u8> {
    let (width, height) = menu_extent(app);
    surface_bytes(
        app.render_window("menu", width.max(1), height.max(1), scale)
            .unwrap(),
    )
}

fn long_wifi_menu_app(label: &str) -> DockApp {
    let mut app = app(label);
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::Wifi);
    app.models.wifi.menu_scan = false;
    app.models.wifi.scanning = false;
    app.models.wifi.scan_deadline_ms = None;
    app.models.refresh_wifi_menu(&mut app.backend);
    app.models.wifi.menu_scan = false;
    app.models.wifi.scanning = false;
    app.models.wifi.scan_deadline_ms = None;
    app.menus.panel_rect = None;
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    app.refresh_live_samples();
    app
}

fn settings_row(app: &DockApp, label: &str) -> usize {
    app.live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(|row| {
            matches!(
                &row.kind,
                crate::menu::RowKind::Entry { label: row_label, .. }
                    if row_label == label
            )
        })
        .unwrap_or_else(|| panic!("settings row {label}"))
}

fn menu_row(app: &DockApp, text: &str) -> usize {
    app.live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(|row| {
            matches!(
                &row.kind,
                crate::menu::RowKind::Menu { text: row_text, .. } if row_text == text
            )
        })
        .unwrap_or_else(|| panic!("menu row {text}"))
}

#[test]
fn wifi_menu_row_click_opens_password_entry_and_submit_connects() {
    let mut app = app("wifi-menu-flow");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::Wifi);
    app.models.wifi.menu_scan = false;
    app.models.wifi.scanning = false;
    app.models.wifi.scan_deadline_ms = None;
    app.models.refresh_wifi_menu(&mut app.backend);
    app.models.wifi.menu_scan = false;
    app.models.wifi.scanning = false;
    app.models.wifi.scan_deadline_ms = None;
    app.menus.panel_rect = None;
    app.sync_open_menu_panel();
    let target = app
        .live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(
            |row| matches!(&row.kind, crate::menu::RowKind::Menu { text, .. } if text == "Cafe0"),
        )
        .expect("Cafe0 row");
    let (x, y) = menu_row_point(&app, target);
    app.register_window(WindowId(9), DockWindowRole::Menu);
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        100,
    );
    assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe0"));
    for keysym in "draft".chars().map(|ch| ch as u32) {
        assert!(app.menu_key(keysym));
    }
    let ctrl = tinshell_app::KeyModifiers {
        ctrl: true,
        ..tinshell_app::KeyModifiers::default()
    };
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    assert!(app.menu_key(0xff08));
    assert!(app.models.wifi.password_buffer.text().is_empty());
    let edit_row = app
        .live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
        .expect("password entry row");
    let model = app.live_menu_model().unwrap();
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_right = panel.right() - crate::menu::MENU_PAD;
    let eye_x = row_right - crate::menu::ROW_R - app.typed_config.appearance.menu.emoji_size / 2.0;
    let (_, eye_y) = menu_row_point(&app, edit_row);
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x: eye_x,
            y: eye_y,
            modifiers: Default::default(),
            serial: None,
        },
        150,
    );
    assert!(app.models.wifi.password_visible);
    assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe0"));
    for keysym in "secret".chars().map(|ch| ch as u32) {
        assert!(app.menu_key(keysym));
    }
    assert_eq!(app.models.wifi.password_buffer.text(), "secret");
    assert!(app.menu_key(0xff0d));
    let connected_with_password = calls.lock().unwrap().iter().any(|call| {
        call["domain"] == "wifi"
            && call["member"] == "connectWifi"
            && call["args"][0] == "Cafe0"
            && call["args"][1] == "secret"
    });
    assert!(connected_with_password);
    assert!(app.models.wifi.password_for.is_none());

    app.models.refresh_wifi_menu(&mut app.backend);
    app.sync_open_menu_panel();
    let target = app
        .live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(
            |row| matches!(&row.kind, crate::menu::RowKind::Menu { text, .. } if text == "Cafe1"),
        )
        .expect("Cafe1 row");
    let (x, y) = menu_row_point(&app, target);
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        200,
    );
    assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe1"));
    assert!(app.menu_key(0xff1b));
    assert!(app.models.wifi.password_for.is_none());
    assert!(app.models.wifi.password_buffer.text().is_empty());
}

#[test]
fn menu_pointer_scrolls_settings_and_toggles_rows_and_capture_overlay_runs_still() {
    let mut app = app("menu-pointer");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    let rows = app.live_menu_model().unwrap().rows;
    assert!(rows.len() > app.typed_config.appearance.menu.max_rows);
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Axis { dx: 0.0, dy: 90.0 },
            source: RuntimeInputSource::Pointer,
            x: 280.0,
            y: 148.0,
            modifiers: Default::default(),
            serial: None,
        },
        100,
    );
    assert!(app.menus.scroll > 0.0);
    let target = app
        .live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(|row| matches!(&row.kind, crate::menu::RowKind::Menu { text, .. } if text == "Record audio"))
        .expect("audio row");
    let (x, y) = menu_row_point(&app, target);
    let before = app.typed_config.screengrab.audio;
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        200,
    );
    assert_ne!(app.typed_config.screengrab.audio, before);

    app.menus.open = Some(MenuKind::ScreengrabCapture);
    app.menus.capture_video = false;
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x: 10.0,
            y: 10.0,
            modifiers: Default::default(),
            serial: None,
        },
        300,
    );
    assert_eq!(app.typed_config.screengrab.capture_mode, "fullscreen");
    app.tick(380);
    let recorded = calls.lock().unwrap().clone();
    assert!(recorded.iter().any(|call| {
        call["domain"] == "screengrab"
            && call["member"] == "resolveGeometry"
            && call["args"][0] == "fullscreen"
    }));
    assert!(
        recorded
            .iter()
            .any(|call| { call["domain"] == "screengrab" && call["member"] == "takeStill" })
    );
}

#[test]
fn screengrab_settings_inline_entries_edit_commit_cancel_and_keep_controls() {
    let mut app = app("settings-edit");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);

    let storage_label = app.typed_config.appearance.icons.screengrab_storage.clone();
    let row = settings_row(&app, &storage_label);
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 50);
    let ctrl = tinshell_app::KeyModifiers {
        ctrl: true,
        ..tinshell_app::KeyModifiers::default()
    };
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    for ch in "/tmp/shots".chars() {
        assert!(app.menu_key(ch as u32));
    }
    assert!(app.menu_key(0xff0d));
    assert_eq!(app.typed_config.screengrab.dir, "/tmp/shots");
    assert_eq!(
        app.config.get("screengrab.dir"),
        Some(&serde_json::json!("/tmp/shots"))
    );

    let row = settings_row(&app, "Filename");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 100);
    assert!(matches!(
        app.menus.edit.as_ref().map(|edit| edit.field),
        Some(crate::menu::ScreengrabField::NameTemplate)
    ));
    for ch in "abc".chars() {
        assert!(app.menu_key(ch as u32));
    }
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    assert!(app.menu_key(0xff08));
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");
    for ch in "shot".chars() {
        assert!(app.menu_key(ch as u32));
    }
    assert!(app.menu_key(0xff08));
    assert!(app.menu_key('t' as u32));
    assert!(app.menu_key(0xff0d));
    assert_eq!(app.typed_config.screengrab.name_template, "shot");
    assert_eq!(
        app.config.get("screengrab.nameTemplate"),
        Some(&serde_json::json!("shot"))
    );
    assert!(app.menus.edit.is_none());

    let row = settings_row(&app, "Filename");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 200);
    assert!(app.menu_key('-' as u32));
    assert!(app.menu_key('x' as u32));
    assert!(app.menu_key(0xff1b));
    assert_eq!(app.typed_config.screengrab.name_template, "shot");
    assert!(app.menus.edit.is_none());

    app.config
        .set("screengrab.format", serde_json::json!("jpg"))
        .unwrap();
    app.sync_config();
    app.sync_open_menu_panel();
    let row = settings_row(&app, "JPEG quality");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 300);
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    for ch in "999".chars() {
        assert!(app.menu_key(ch as u32));
    }
    assert!(app.menu_key(0xff0d));
    assert_eq!(app.typed_config.screengrab.jpeg_quality, 100.0);

    let row = settings_row(&app, "Frame rate");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 400);
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    for ch in "300".chars() {
        assert!(app.menu_key(ch as u32));
    }
    assert!(app.menu_key(0xff0d));
    assert_eq!(app.typed_config.screengrab.framerate, 240.0);

    let row = menu_row(&app, "Still format");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 500);
    assert_eq!(app.typed_config.screengrab.format, "png");

    let row = menu_row(&app, "Record audio");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    let before_audio = app.typed_config.screengrab.audio;
    menu_press(&mut app, x, y, 600);
    assert_ne!(app.typed_config.screengrab.audio, before_audio);

    app.apply_menu_action(crate::menu::MenuAction::SgReset, 700);
    let defaults = crate::config::DockConfig::default();
    assert_eq!(
        app.typed_config.screengrab.name_template,
        defaults.screengrab.name_template
    );
    assert_eq!(
        app.typed_config.screengrab.jpeg_quality,
        defaults.screengrab.jpeg_quality
    );
    assert_eq!(
        app.typed_config.screengrab.framerate,
        defaults.screengrab.framerate
    );
    assert_eq!(app.typed_config.screengrab.audio, defaults.screengrab.audio);
}

#[test]
fn dock_text_entries_ignore_modifier_keys_and_keep_shortcuts() {
    let mut app = app("modifier-entries");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    let row = settings_row(&app, "Filename");
    scroll_menu_to_row(&mut app, row);
    let (x, y) = menu_row_point(&app, row);
    menu_press(&mut app, x, y, 50);
    let ctrl = tinshell_app::KeyModifiers {
        ctrl: true,
        ..tinshell_app::KeyModifiers::default()
    };
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    assert!(app.menu_key(0xff08));
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");
    for ch in "ab".chars() {
        assert!(app.menu_key(ch as u32));
    }
    assert!(app.menu_key_with(0xff08, ctrl, None));
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");
    for ch in "ab".chars() {
        assert!(app.menu_key(ch as u32));
    }
    for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
        assert!(app.menu_key_with(keysym, tinshell_app::KeyModifiers::default(), None));
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(9),
                keycode: 0,
                keysym: Some(keysym),
                utf8: None,
                pressed: false,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            60,
        );
    }
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "ab");
    assert!(app.menu_key(0xff51));
    assert!(app.menu_key(0xff53));
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "ab");
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    assert!(app.menu_key(0xff08));
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.text(), "");

    app.menus.open = Some(MenuKind::Wifi);
    app.models.wifi.password_for = Some("Cafe0".into());
    app.models.wifi.password_buffer.set_text("");
    for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03] {
        assert!(app.menu_key_with(keysym, tinshell_app::KeyModifiers::default(), None));
    }
    assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe0"));
    assert!(app.models.wifi.password_buffer.text().is_empty());
    assert!(app.menu_key_with(
        u32::from('p'),
        tinshell_app::KeyModifiers::default(),
        Some("p")
    ));
    assert_eq!(app.models.wifi.password_buffer.text(), "p");
    app.handle_window_event(
        &WindowEvent::Key {
            window: WindowId(9),
            keycode: 0,
            keysym: Some(0xffeb),
            utf8: None,
            pressed: false,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
        70,
    );
    assert_eq!(app.models.wifi.password_buffer.text(), "p");
    assert!(app.menu_key_with('a' as u32, ctrl, None));
    assert!(app.menu_key(0xff08));
    assert!(app.models.wifi.password_buffer.text().is_empty());
    assert!(app.menu_key(0xff1b));
    assert!(app.models.wifi.password_for.is_none());
}

#[test]
fn lock_session_notifications_step_toggles_dnd_through_the_applet_domain() {
    struct NotifyFake {
        calls: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
    }
    impl tinshell_applets::domains::Domain for NotifyFake {
        fn name(&self) -> &'static str {
            "notifications"
        }
        fn members(&self) -> &'static [&'static str] {
            &["isDndEnabled", "setDnd"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            if member == "setDnd" {
                let desired = args[0].as_bool().expect("bool setDnd argument");
                self.calls.lock().unwrap().push(desired);
                return Ok(serde_json::Value::Bool(desired));
            }
            Ok(serde_json::Value::Bool(false))
        }
    }
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(NotifyFake {
        calls: calls.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
        std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
    crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
        backend: &mut backend,
        models: &mut models,
        config: &config,
        key: "lockSession",
        step: 1,
        now_ms: 1_000,
        external: &external,
        home: std::path::Path::new("/tmp"),
    });
    assert_eq!(calls.lock().unwrap().as_slice(), &[true]);
    assert!(models.lock_session.dnd_enabled);
    assert_eq!(models.step_emojis("lockSession", &config)[1], "\u{f1f6}");
    crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
        backend: &mut backend,
        models: &mut models,
        config: &config,
        key: "lockSession",
        step: 1,
        now_ms: 2_000,
        external: &external,
        home: std::path::Path::new("/tmp"),
    });
    assert_eq!(calls.lock().unwrap().as_slice(), &[true, false]);
    assert!(!models.lock_session.dnd_enabled);
    assert_eq!(models.step_emojis("lockSession", &config)[1], "\u{f0f3}");
}

#[test]
fn performance_drift_restore_reapplies_stored_profile_once() {
    struct ProfileFake {
        writes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl tinshell_applets::domains::Domain for ProfileFake {
        fn name(&self) -> &'static str {
            "power-profile"
        }
        fn members(&self) -> &'static [&'static str] {
            &[
                "readProfile",
                "profileStore.get",
                "profileStore.set",
                "writeProfile",
            ]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "readProfile" => Ok(serde_json::json!("performance")),
                "profileStore.get" => Ok(serde_json::json!("balanced")),
                "writeProfile" => {
                    self.writes
                        .lock()
                        .unwrap()
                        .push(args[0].as_str().unwrap_or("").to_string());
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::json!(true)),
            }
        }
    }
    let mut backend = tinshell_applets::Backend::empty();
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    backend.register_domain(Box::new(ProfileFake {
        writes: writes.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    models.performance.auto_mode = false;
    let config = crate::config::DockConfig::default();
    models.refresh_group(&mut backend, &config, "performance", 1_000, None, None);
    assert_eq!(models.performance.profile, "balanced");
    assert_eq!(writes.lock().unwrap().as_slice(), ["balanced"]);
    models.refresh_group(&mut backend, &config, "performance", 2_000, None, None);
    assert_eq!(writes.lock().unwrap().len(), 1);
}

#[test]
fn performance_gpu_telemetry_passes_configured_aggregation_mode() {
    struct ModeFake {
        calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }
    impl tinshell_applets::domains::Domain for ModeFake {
        fn name(&self) -> &'static str {
            "system"
        }
        fn members(&self) -> &'static [&'static str] {
            &["systemTick", "gpuColour", "gpuTelemetry"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(match member {
                "systemTick" => serde_json::json!({"gpuStatus": "active"}),
                "gpuColour" => serde_json::json!("red"),
                "gpuTelemetry" => {
                    self.calls
                        .lock()
                        .unwrap()
                        .push(args.first().cloned().unwrap_or(serde_json::Value::Null));
                    serde_json::json!({
                        "status": "active",
                        "client": true,
                        "usagePct": 50.0,
                        "vramPct": 10.0
                    })
                }
                _ => serde_json::Value::Null,
            })
        }
    }
    for (override_mode, expected) in [
        (Some("busiest"), "busiest"),
        (Some("probability"), "probability"),
        (Some("unknown"), "probability"),
        (None, "probability"),
    ] {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(ModeFake {
            calls: calls.clone(),
        }));
        let config = match override_mode {
            Some(mode) => crate::config::DockConfig::from_value(&serde_json::json!({
                "appearance": {"gpuUsageAggregation": mode}
            })),
            None => crate::config::DockConfig::default(),
        };
        let mut models = crate::applet_live::LiveModels::new();
        models.refresh_group(&mut backend, &config, "performance", 1_000, None, None);
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            [serde_json::json!(expected)]
        );
    }
}

#[test]
fn performance_gpu_telemetry_probes_only_when_active_and_cools_down_when_idle() {
    struct GpuFake {
        state: std::sync::Arc<std::sync::Mutex<(String, f64, f64)>>,
        telemetry_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl tinshell_applets::domains::Domain for GpuFake {
        fn name(&self) -> &'static str {
            "system"
        }
        fn members(&self) -> &'static [&'static str] {
            &["systemTick", "gpuColour", "gpuTelemetry"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            let (status, usage, vram) = self.state.lock().unwrap().clone();
            Ok(match member {
                "systemTick" => serde_json::json!({"gpuStatus": status}),
                "gpuColour" => serde_json::json!("red"),
                "gpuTelemetry" => {
                    self.telemetry_calls
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    serde_json::json!({
                        "status": status,
                        "usagePct": usage,
                        "vramPct": vram
                    })
                }
                _ => serde_json::Value::Null,
            })
        }
    }
    let state = std::sync::Arc::new(std::sync::Mutex::new(("suspended".to_string(), 0.0, 0.0)));
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(GpuFake {
        state: state.clone(),
        telemetry_calls: calls.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    let refresh = |models: &mut crate::applet_live::LiveModels,
                   backend: &mut tinshell_applets::Backend,
                   now: u64| {
        models.refresh_group(backend, &config, "performance", now, None, None);
    };

    refresh(&mut models, &mut backend, 1_000);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "suspended dGPU must not be queried"
    );
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);
    assert!(!models.performance.gpu_spinner.is_active());

    *state.lock().unwrap() = ("active".to_string(), 42.0, 21.0);
    refresh(&mut models, &mut backend, 2_000);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(models.performance.gpu_spinner.is_active());
    assert!(models.performance.gpu_spinner.is_stopping());
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);
    models.tick(&mut backend, &config, 2_000);
    let spinner_sample = models.step_sample("performance", &config, 2_000.0, 0.0, None);
    match spinner_sample.icon {
        crate::live::StepIcon::Performance {
            gpu_usage,
            vram_usage,
            gpu_spinner,
            ..
        } => {
            assert_eq!(gpu_usage, None);
            assert_eq!(vram_usage, None);
            assert!(gpu_spinner.is_some(), "spinner occupies the inner slot");
        }
        _ => panic!("expected performance icon"),
    }

    refresh(&mut models, &mut backend, 2_500);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "spinner finishing cycle does not probe again"
    );
    models.tick(&mut backend, &config, 2_600);
    assert!(!models.performance.gpu_spinner.is_active());
    assert_eq!(models.performance.gpu_smoother.reading(), Some(42.0));
    assert_eq!(models.performance.vram_smoother.reading(), Some(21.0));
    assert_eq!(models.performance.gpu_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.vram_smoother.display_value(), Some(0.0));
    assert_eq!(
        models.performance.gpu_smoother.value(),
        0.0,
        "live rings grow from zero after the spinner finishes"
    );
    assert_eq!(models.performance.vram_smoother.value(), 0.0);

    refresh(&mut models, &mut backend, 3_000);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    refresh(&mut models, &mut backend, 5_600);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

    *state.lock().unwrap() = ("active".to_string(), 0.0, 0.0);
    refresh(&mut models, &mut backend, 8_600);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(models.performance.gpu_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.vram_smoother.display_value(), Some(0.0));
    refresh(&mut models, &mut backend, 9_000);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "idle active GPU backs off so it can runtime-suspend"
    );
    refresh(&mut models, &mut backend, 38_600);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);

    *state.lock().unwrap() = ("suspended".to_string(), 0.0, 0.0);
    refresh(&mut models, &mut backend, 45_000);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);
    assert!(!models.performance.gpu_spinner.is_active());
}

#[test]
fn performance_gpu_spinner_starts_while_resuming_without_probing() {
    struct ResumingFake {
        status: std::sync::Arc<std::sync::Mutex<String>>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl tinshell_applets::domains::Domain for ResumingFake {
        fn name(&self) -> &'static str {
            "system"
        }
        fn members(&self) -> &'static [&'static str] {
            &["systemTick", "gpuColour", "gpuTelemetry"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            let status = self.status.lock().unwrap().clone();
            Ok(match member {
                "systemTick" => serde_json::json!({"gpuStatus": status}),
                "gpuColour" => serde_json::json!("yellow"),
                "gpuTelemetry" => {
                    self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    serde_json::json!({
                        "status": status,
                        "client": true,
                        "usagePct": 30.0,
                        "vramPct": 40.0
                    })
                }
                _ => serde_json::Value::Null,
            })
        }
    }
    let status = std::sync::Arc::new(std::sync::Mutex::new("resuming".to_string()));
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(ResumingFake {
        status: status.clone(),
        calls: calls.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    models.refresh_group(&mut backend, &config, "performance", 1_000, None, None);
    assert!(models.performance.gpu_spinner.is_active());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    let frame = models.performance.gpu_spinner.sample(1_000.0).unwrap();
    assert_eq!(
        frame.phase,
        tinshell_applets::ring_spinner::ChasePhase::Filling
    );
    assert_eq!(models.performance.gpu_smoother.display_value(), None);

    *status.lock().unwrap() = "active".to_string();
    models.refresh_group(&mut backend, &config, "performance", 1_200, None, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(models.performance.gpu_spinner.is_stopping());
    models.refresh_group(&mut backend, &config, "performance", 1_400, None, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    models.tick(&mut backend, &config, 1_800);
    assert!(!models.performance.gpu_spinner.is_active());
    assert_eq!(models.performance.gpu_smoother.reading(), Some(30.0));
    assert_eq!(models.performance.vram_smoother.reading(), Some(40.0));
    assert_eq!(models.performance.gpu_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.vram_smoother.display_value(), Some(0.0));
}

#[test]
fn performance_gpu_telemetry_without_external_client_clears_rings_and_backs_off() {
    struct NoClientFake {
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl tinshell_applets::domains::Domain for NoClientFake {
        fn name(&self) -> &'static str {
            "system"
        }
        fn members(&self) -> &'static [&'static str] {
            &["systemTick", "gpuColour", "gpuTelemetry"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(match member {
                "systemTick" => serde_json::json!({"gpuStatus": "active"}),
                "gpuColour" => serde_json::json!("red"),
                "gpuTelemetry" => {
                    self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    serde_json::json!({
                        "status": "active",
                        "client": false,
                        "usagePct": null,
                        "vramPct": null
                    })
                }
                _ => serde_json::Value::Null,
            })
        }
    }
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(NoClientFake {
        calls: calls.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    models.refresh_group(&mut backend, &config, "performance", 1_000, None, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(models.performance.gpu_spinner.is_stopping());
    models.tick(&mut backend, &config, 1_600);
    assert!(!models.performance.gpu_spinner.is_active());
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    models.refresh_group(&mut backend, &config, "performance", 10_000, None, None);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "clientless active tail backs off without further probes"
    );
}

#[test]
fn performance_gpu_telemetry_unavailable_clears_rings_without_hiding_applet() {
    struct NoTelemetry;
    impl tinshell_applets::domains::Domain for NoTelemetry {
        fn name(&self) -> &'static str {
            "system"
        }
        fn members(&self) -> &'static [&'static str] {
            &["systemTick", "gpuColour", "gpuTelemetry"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(match member {
                "systemTick" => serde_json::json!({"gpuStatus": "active"}),
                "gpuColour" => serde_json::json!("red"),
                "gpuTelemetry" => serde_json::json!({
                    "status": "active",
                    "usagePct": null,
                    "vramPct": null
                }),
                _ => serde_json::Value::Null,
            })
        }
    }
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(NoTelemetry));
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    models.refresh_group(&mut backend, &config, "performance", 1_000, None, None);
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);
    assert_eq!(models.performance.gpu_colour, "red");
    let sample = models.step_sample("performance", &config, 1_000.0, 0.0, None);
    match sample.icon {
        crate::live::StepIcon::Performance {
            gpu_usage,
            vram_usage,
            ..
        } => {
            assert_eq!(gpu_usage, None);
            assert_eq!(vram_usage, None);
        }
        _ => panic!("expected performance icon"),
    }
}

#[derive(Debug, Clone)]
struct PerformanceGpuState {
    status: String,
    client: bool,
    usage: Option<f64>,
    vram: Option<f64>,
    fail: bool,
}

impl PerformanceGpuState {
    fn active(usage: f64, vram: f64) -> Self {
        Self {
            status: "active".to_string(),
            client: true,
            usage: Some(usage),
            vram: Some(vram),
            fail: false,
        }
    }

    fn with_status(status: &str) -> Self {
        Self {
            status: status.to_string(),
            client: false,
            usage: None,
            vram: None,
            fail: false,
        }
    }
}

struct PerformanceGpuFake {
    state: std::sync::Arc<std::sync::Mutex<PerformanceGpuState>>,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl tinshell_applets::domains::Domain for PerformanceGpuFake {
    fn name(&self) -> &'static str {
        "system"
    }
    fn members(&self) -> &'static [&'static str] {
        &["systemTick", "gpuColour", "gpuTelemetry"]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        let state = self.state.lock().unwrap().clone();
        Ok(match member {
            "systemTick" => serde_json::json!({"gpuStatus": state.status}),
            "gpuColour" => serde_json::json!("red"),
            "gpuTelemetry" => {
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if state.fail {
                    return Err(tinshell_ipc::applets::AppletError {
                        kind: tinshell_ipc::applets::AppletErrorKind::CallFailed,
                        message: "gpu query failed".to_string(),
                    });
                }
                serde_json::json!({
                    "status": state.status,
                    "client": state.client,
                    "usagePct": state.usage,
                    "vramPct": state.vram
                })
            }
            _ => serde_json::Value::Null,
        })
    }
}

fn performance_gpu_setup(
    state: PerformanceGpuState,
) -> (
    crate::applet_live::LiveModels,
    tinshell_applets::Backend,
    std::sync::Arc<std::sync::Mutex<PerformanceGpuState>>,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    let state = std::sync::Arc::new(std::sync::Mutex::new(state));
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(PerformanceGpuFake {
        state: state.clone(),
        calls: calls.clone(),
    }));
    (crate::applet_live::LiveModels::new(), backend, state, calls)
}

fn resolve_live_performance_rings(
    models: &mut crate::applet_live::LiveModels,
    backend: &mut tinshell_applets::Backend,
    config: &crate::config::DockConfig,
    start_ms: u64,
) -> u64 {
    models.refresh_group(backend, config, "performance", start_ms, None, None);
    models.tick(backend, config, start_ms + 600);
    assert!(!models.performance.gpu_spinner.is_active());
    let mut now = start_ms + 600;
    let end = now + 1_000;
    while now < end
        && (models.performance.gpu_smoother.value() <= 10.0
            || models.performance.vram_smoother.value() <= 1.0)
    {
        now += 17;
        models.tick(backend, config, now);
    }
    assert!(models.performance.gpu_smoother.value() > 10.0);
    assert!(models.performance.vram_smoother.value() > 1.0);
    now
}

#[test]
fn performance_gpu_rings_ease_to_zero_before_hiding_on_suspend_and_resume() {
    let (mut models, mut backend, state, calls) =
        performance_gpu_setup(PerformanceGpuState::with_status("suspended"));
    let config = crate::config::DockConfig::default();
    models.refresh_group(&mut backend, &config, "performance", 500, None, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);

    *state.lock().unwrap() = PerformanceGpuState::active(60.0, 40.0);
    let now = resolve_live_performance_rings(&mut models, &mut backend, &config, 1_000);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(models.performance.gpu_smoother.reading(), Some(60.0));
    assert_eq!(models.performance.vram_smoother.reading(), Some(40.0));
    let gpu_before = models.performance.gpu_smoother.value();
    let vram_before = models.performance.vram_smoother.value();
    assert_eq!(
        models.performance.gpu_smoother.display_value(),
        Some(gpu_before)
    );
    assert_eq!(
        models.performance.vram_smoother.display_value(),
        Some(vram_before)
    );

    *state.lock().unwrap() = PerformanceGpuState::with_status("suspended");
    let suspend_now = now + 20;
    models.refresh_group(
        &mut backend,
        &config,
        "performance",
        suspend_now,
        None,
        None,
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "suspended dGPU keeps the no-query guard"
    );
    assert_eq!(
        models.performance.gpu_smoother.display_value(),
        Some(gpu_before)
    );
    assert_eq!(
        models.performance.vram_smoother.display_value(),
        Some(vram_before)
    );
    assert_eq!(models.performance.gpu_smoother.reading(), None);
    assert_eq!(models.performance.vram_smoother.reading(), None);
    assert!(models.performance.gpu_smoother.next_deadline_ms().is_some());
    assert!(
        models
            .performance
            .vram_smoother
            .next_deadline_ms()
            .is_some()
    );
    let fading_sample = models.step_sample("performance", &config, suspend_now as f64, 0.0, None);
    match fading_sample.icon {
        crate::live::StepIcon::Performance {
            gpu_usage,
            vram_usage,
            gpu_spinner,
            ..
        } => {
            assert_eq!(gpu_usage, Some(gpu_before));
            assert_eq!(vram_usage, Some(vram_before));
            assert!(gpu_spinner.is_none());
        }
        _ => panic!("expected performance icon"),
    }

    let mut t = suspend_now + 17;
    models.tick(&mut backend, &config, t);
    let gpu_mid = models.performance.gpu_smoother.value();
    let vram_mid = models.performance.vram_smoother.value();
    assert!(gpu_mid > 0.0 && gpu_mid < gpu_before);
    assert!(vram_mid > 0.0 && vram_mid < vram_before);
    assert_eq!(
        models.performance.gpu_smoother.display_value(),
        Some(gpu_mid)
    );
    assert_eq!(
        models.performance.vram_smoother.display_value(),
        Some(vram_mid)
    );
    assert!(models.performance.gpu_smoother.next_deadline_ms().is_some());
    assert!(models.next_deadline_ms(t as f64, &config).is_some());

    for _ in 0..500 {
        if models.performance.gpu_smoother.display_value().is_none()
            && models.performance.vram_smoother.display_value().is_none()
        {
            break;
        }
        t += 17;
        models.tick(&mut backend, &config, t);
    }
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);
    assert!(models.performance.gpu_smoother.next_deadline_ms().is_none());
    assert!(
        models
            .performance
            .vram_smoother
            .next_deadline_ms()
            .is_none()
    );
    let hidden_sample = models.step_sample("performance", &config, t as f64, 0.0, None);
    match hidden_sample.icon {
        crate::live::StepIcon::Performance {
            gpu_usage,
            vram_usage,
            gpu_spinner,
            ..
        } => {
            assert_eq!(gpu_usage, None);
            assert_eq!(vram_usage, None);
            assert!(gpu_spinner.is_none());
        }
        _ => panic!("expected performance icon"),
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

    *state.lock().unwrap() = PerformanceGpuState::with_status("resuming");
    let resuming_now = t + 50;
    models.refresh_group(
        &mut backend,
        &config,
        "performance",
        resuming_now,
        None,
        None,
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(models.performance.gpu_spinner.is_active());
    assert_eq!(models.performance.gpu_smoother.display_value(), None);

    *state.lock().unwrap() = PerformanceGpuState::active(35.0, 15.0);
    let active_now = resuming_now + 50;
    models.refresh_group(&mut backend, &config, "performance", active_now, None, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(models.performance.gpu_spinner.is_stopping());
    models.tick(&mut backend, &config, active_now + 600);
    assert!(!models.performance.gpu_spinner.is_active());
    assert_eq!(models.performance.gpu_smoother.reading(), Some(35.0));
    assert_eq!(models.performance.vram_smoother.reading(), Some(15.0));
    assert_eq!(models.performance.gpu_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.vram_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.gpu_smoother.value(), 0.0);
    let mut resume_t = active_now + 600;
    for _ in 0..100 {
        resume_t += 17;
        models.tick(&mut backend, &config, resume_t);
        if models.performance.gpu_smoother.value() > 0.0 {
            break;
        }
    }
    assert!(models.performance.gpu_smoother.value() > 0.0);
    assert!(models.performance.vram_smoother.value() > 0.0);
}

#[test]
fn performance_gpu_resuming_fades_visible_rings_before_spinner_starts() {
    let (mut models, mut backend, state, calls) =
        performance_gpu_setup(PerformanceGpuState::active(60.0, 40.0));
    let config = crate::config::DockConfig::default();
    let now = resolve_live_performance_rings(&mut models, &mut backend, &config, 1_000);
    let gpu_before = models.performance.gpu_smoother.value();
    assert_eq!(models.performance.gpu_smoother.reading(), Some(60.0));
    assert_eq!(models.performance.vram_smoother.reading(), Some(40.0));
    assert_eq!(
        models.performance.gpu_smoother.display_value(),
        Some(gpu_before)
    );

    *state.lock().unwrap() = PerformanceGpuState::with_status("resuming");
    let resuming_now = now + 20;
    models.refresh_group(
        &mut backend,
        &config,
        "performance",
        resuming_now,
        None,
        None,
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        models.performance.gpu_smoother.display_value(),
        Some(gpu_before)
    );
    assert_eq!(models.performance.gpu_smoother.reading(), None);
    assert!(models.performance.gpu_spinner_deferred);
    assert!(!models.performance.gpu_spinner.is_active());
    let sample = models.step_sample("performance", &config, resuming_now as f64, 0.0, None);
    match sample.icon {
        crate::live::StepIcon::Performance {
            gpu_usage,
            vram_usage,
            gpu_spinner,
            ..
        } => {
            assert_eq!(gpu_usage, Some(gpu_before));
            assert!(vram_usage.is_some_and(|value| value > 0.0));
            assert!(gpu_spinner.is_none(), "spinner waits for fading rings");
        }
        _ => panic!("expected performance icon"),
    }

    let mut t = resuming_now;
    models.tick(&mut backend, &config, t + 17);
    t += 17;
    let mid = models.performance.gpu_smoother.value();
    assert!(mid > 0.0 && mid < gpu_before);
    assert!(models.performance.gpu_smoother.display_value().is_some());
    assert!(!models.performance.gpu_spinner.is_active());
    for _ in 0..500 {
        if models.performance.gpu_smoother.display_value().is_none()
            && models.performance.vram_smoother.display_value().is_none()
        {
            break;
        }
        t += 17;
        models.tick(&mut backend, &config, t);
    }
    assert_eq!(models.performance.gpu_smoother.display_value(), None);
    assert_eq!(models.performance.vram_smoother.display_value(), None);
    assert!(!models.performance.gpu_spinner_deferred);
    assert!(models.performance.gpu_spinner.is_active());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let spinner_sample = models.step_sample("performance", &config, t as f64, 0.0, None);
    match spinner_sample.icon {
        crate::live::StepIcon::Performance { gpu_spinner, .. } => {
            assert!(gpu_spinner.is_some(), "spinner starts after rings settle");
        }
        _ => panic!("expected performance icon"),
    }

    *state.lock().unwrap() = PerformanceGpuState::active(50.0, 20.0);
    let active_now = t + 50;
    models.refresh_group(&mut backend, &config, "performance", active_now, None, None);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(models.performance.gpu_spinner.is_stopping());
    models.tick(&mut backend, &config, active_now + 600);
    assert!(!models.performance.gpu_spinner.is_active());
    assert_eq!(models.performance.gpu_smoother.reading(), Some(50.0));
    assert_eq!(models.performance.vram_smoother.reading(), Some(20.0));
    assert_eq!(models.performance.gpu_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.vram_smoother.display_value(), Some(0.0));
}

#[test]
fn performance_gpu_telemetry_null_or_failed_eases_rings_before_hiding() {
    for fail in [false, true] {
        let (mut models, mut backend, state, calls) =
            performance_gpu_setup(PerformanceGpuState::active(60.0, 40.0));
        let config = crate::config::DockConfig::default();
        let now = resolve_live_performance_rings(&mut models, &mut backend, &config, 1_000);
        let gpu_before = models.performance.gpu_smoother.value();
        let vram_before = models.performance.vram_smoother.value();
        assert_eq!(models.performance.gpu_smoother.reading(), Some(60.0));
        assert_eq!(models.performance.vram_smoother.reading(), Some(40.0));
        *state.lock().unwrap() = PerformanceGpuState {
            status: "active".to_string(),
            client: true,
            usage: None,
            vram: None,
            fail,
        };
        let probe_now = (now + 5_000).max(4_000);
        models.refresh_group(&mut backend, &config, "performance", probe_now, None, None);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            models.performance.gpu_smoother.display_value(),
            Some(gpu_before)
        );
        assert_eq!(
            models.performance.vram_smoother.display_value(),
            Some(vram_before)
        );
        assert_eq!(models.performance.gpu_smoother.reading(), None);
        assert_eq!(models.performance.vram_smoother.reading(), None);
        let mut t = probe_now + 17;
        models.tick(&mut backend, &config, t);
        let gpu_mid = models.performance.gpu_smoother.value();
        let vram_mid = models.performance.vram_smoother.value();
        assert!(gpu_mid > 0.0 && gpu_mid < gpu_before);
        assert!(vram_mid > 0.0 && vram_mid < vram_before);
        assert!(models.performance.gpu_smoother.display_value().is_some());
        assert!(models.performance.vram_smoother.display_value().is_some());
        for _ in 0..500 {
            if models.performance.gpu_smoother.display_value().is_none()
                && models.performance.vram_smoother.display_value().is_none()
            {
                break;
            }
            t += 17;
            models.tick(&mut backend, &config, t);
        }
        assert_eq!(models.performance.gpu_smoother.display_value(), None);
        assert_eq!(models.performance.vram_smoother.display_value(), None);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}

#[test]
fn performance_cpu_and_ram_rings_ease_to_zero_and_return_on_telemetry_loss() {
    use std::sync::{Arc, Mutex};
    struct CpuLossFake {
        cpu: Arc<Mutex<Option<f64>>>,
        ram: Arc<Mutex<Option<f64>>>,
    }
    impl tinshell_applets::domains::Domain for CpuLossFake {
        fn name(&self) -> &'static str {
            "cpu"
        }
        fn members(&self) -> &'static [&'static str] {
            &["cpuUtilization", "ramUtilization", "cpuTemperature"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            let value = match member {
                "cpuUtilization" => *self.cpu.lock().unwrap(),
                "ramUtilization" => *self.ram.lock().unwrap(),
                "cpuTemperature" => Some(50.0),
                _ => None,
            };
            if member == "cpuUtilization" || member == "ramUtilization" {
                return value.map(serde_json::Value::from).ok_or_else(|| {
                    tinshell_ipc::applets::AppletError {
                        kind: tinshell_ipc::applets::AppletErrorKind::CallFailed,
                        message: "reading unavailable".to_string(),
                    }
                });
            }
            Ok(match value {
                Some(value) => serde_json::json!(value),
                None => serde_json::Value::Null,
            })
        }
    }
    let cpu = Arc::new(Mutex::new(Some(35.0)));
    let ram = Arc::new(Mutex::new(Some(60.0)));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(CpuLossFake {
        cpu: cpu.clone(),
        ram: ram.clone(),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    models.performance.visible = true;
    models.refresh_group(&mut backend, &config, "performance", 0, None, None);
    assert_eq!(models.performance.cpu_smoother.reading(), Some(35.0));
    assert_eq!(models.performance.cpu_smoother.display_value(), Some(35.0));
    assert_eq!(models.performance.ram_smoother.reading(), Some(60.0));
    assert_eq!(models.performance.ram_smoother.display_value(), Some(60.0));
    assert!(!models.performance.cpu_smoother.is_running());
    assert!(!models.performance.ram_smoother.is_running());

    *cpu.lock().unwrap() = None;
    *ram.lock().unwrap() = None;
    models.refresh_group(&mut backend, &config, "performance", 100, None, None);
    assert_eq!(models.performance.cpu_smoother.reading(), None);
    assert_eq!(models.performance.ram_smoother.reading(), None);
    assert_eq!(models.performance.cpu_smoother.display_value(), Some(35.0));
    assert_eq!(models.performance.ram_smoother.display_value(), Some(60.0));
    assert!(models.performance.cpu_smoother.is_running());
    assert!(models.performance.ram_smoother.is_running());
    models.tick(&mut backend, &config, 117);
    let cpu_mid = models.performance.cpu_smoother.value();
    let ram_mid = models.performance.ram_smoother.value();
    assert!(cpu_mid > 0.0 && cpu_mid < 35.0);
    assert!(ram_mid > 0.0 && ram_mid < 60.0);
    assert_eq!(
        models.performance.cpu_smoother.display_value(),
        Some(cpu_mid)
    );
    assert_eq!(
        models.performance.ram_smoother.display_value(),
        Some(ram_mid)
    );
    let mut now = 117;
    for _ in 0..500 {
        if models.performance.cpu_smoother.display_value().is_none()
            && models.performance.ram_smoother.display_value().is_none()
        {
            break;
        }
        now += 17;
        models.tick(&mut backend, &config, now);
    }
    assert_eq!(models.performance.cpu_smoother.display_value(), None);
    assert_eq!(models.performance.ram_smoother.display_value(), None);
    assert_eq!(models.performance.cpu_smoother.value(), 0.0);
    assert_eq!(models.performance.ram_smoother.value(), 0.0);
    assert!(models.performance.cpu_smoother.next_deadline_ms().is_none());
    assert!(models.performance.ram_smoother.next_deadline_ms().is_none());
    let sample = models.step_sample("performance", &config, now as f64, 0.0, None);
    match sample.icon {
        crate::live::StepIcon::Performance { cpu, ram, .. } => {
            assert_eq!(cpu, 0.0);
            assert_eq!(ram, 0.0);
        }
        _ => panic!("expected performance icon"),
    }

    *cpu.lock().unwrap() = Some(20.0);
    *ram.lock().unwrap() = Some(30.0);
    models.refresh_group(&mut backend, &config, "performance", now + 50, None, None);
    assert_eq!(models.performance.cpu_smoother.reading(), Some(20.0));
    assert_eq!(models.performance.ram_smoother.reading(), Some(30.0));
    assert_eq!(models.performance.cpu_smoother.display_value(), Some(0.0));
    assert_eq!(models.performance.ram_smoother.display_value(), Some(0.0));
    assert!(models.performance.cpu_smoother.is_running());
    assert!(models.performance.ram_smoother.is_running());
    now += 50;
    for _ in 0..500 {
        if !models.performance.cpu_smoother.is_running()
            && !models.performance.ram_smoother.is_running()
        {
            break;
        }
        now += 17;
        models.tick(&mut backend, &config, now);
    }
    assert_eq!(models.performance.cpu_smoother.value(), 20.0);
    assert_eq!(models.performance.ram_smoother.value(), 30.0);
    assert_eq!(models.performance.cpu_smoother.display_value(), Some(20.0));
    assert_eq!(models.performance.ram_smoother.display_value(), Some(30.0));
}

#[test]
fn idle_tick_skips_full_work_until_deadline_or_scene_dirty() {
    let mut app = app("idle-tick");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.router.note_geometry_commit(-1000.0);
    app.host_tick(10_000);
    let deadline = app.cached_deadline_ms().expect("dock deadline");
    assert!(deadline > 10_000);
    let full = app.full_tick_count;
    for _ in 0..16 {
        app.host_tick(10_001);
    }
    assert_eq!(
        app.full_tick_count, full,
        "idle host ticks before the deadline skip full timer work"
    );
    app.mark_scene_dirty();
    app.host_tick(10_002);
    assert_eq!(app.full_tick_count, full + 1);
    let due = app.cached_deadline_ms().expect("dock deadline");
    app.host_tick(due);
    assert_eq!(app.full_tick_count, full + 2);
}

#[test]
fn window_event_keeps_bindings_revision_until_signature_changes() {
    use tinshell_app::WindowApplication;
    let mut app = app("binding-event");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.router.note_geometry_commit(-1000.0);
    app.tick(10_000);
    let revision = app.bindings_revision;
    WindowApplication::window_event(
        &mut app,
        "pill",
        &WindowEvent::Focus {
            window: WindowId(1),
            focused: true,
        },
    );
    app.tick(10_000);
    assert_eq!(
        app.bindings_revision, revision,
        "window events without binding changes reuse the revision"
    );
    app.mark_scene_dirty();
    app.tick(10_000);
    assert_eq!(app.bindings_revision, revision);
    app.commit_position("top-left");
    app.mark_scene_dirty();
    app.tick(10_000);
    assert_ne!(
        app.bindings_revision, revision,
        "layout changes still bump the bindings revision"
    );
}

#[test]
fn idle_ticks_keep_dock_fingerprints_and_samples_stable() {
    let mut app = app("idle-fp");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.router.note_geometry_commit(-1000.0);
    for _ in 0..64 {
        app.tick(10_000);
    }
    assert!(
        app.next_deadline_ms()
            .is_none_or(|deadline| deadline > 10_000)
    );
    let before = app.scene_window_fingerprints();
    let refreshes = app.sample_refresh_count;
    for _ in 0..8 {
        app.tick(10_000);
    }
    assert_eq!(app.sample_refresh_count, refreshes);
    assert_eq!(app.scene_window_fingerprints(), before);
}

#[test]
fn media_applet_stays_visible_while_external_player_plays_past_idle_and_hides_on_no_player() {
    let mut app = app("media-external");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.router.note_geometry_commit(-1000.0);
    app.models.apply_media_update(
        &serde_json::json!({"event": [{
            "playing": true,
            "noPlayer": false,
            "positionUs": 0,
            "lengthUs": 180_000_000,
            "player": "chromium",
            "title": "Song",
            "artist": "Artist",
            "sampledAtUs": 1_000_000
        }]}),
        &app.typed_config,
        1_000.0,
    );
    app.sync_model_visibility();
    app.row.settle_animations();
    assert!(!app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
    for now in [1_000, 10_000, 100_000, 400_000] {
        app.host_now_ms = now;
        app.models.tick(&mut app.backend, &app.typed_config, now);
        let settled = app.sync_model_visibility();
        app.apply_route_events(settled, now as f64);
        assert!(!app.models.media.hidden);
        assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
    }
    app.models.apply_media_update(
        &serde_json::json!({"event": [{
            "playing": false,
            "noPlayer": true,
            "positionUs": 0,
            "lengthUs": 0,
            "player": "",
            "title": "",
            "artist": "",
            "sampledAtUs": 401_000_000
        }]}),
        &app.typed_config,
        401_000.0,
    );
    app.sync_model_visibility();
    assert!(!app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
    app.models
        .tick(&mut app.backend, &app.typed_config, 401_999);
    app.sync_model_visibility();
    assert!(!app.models.media.hidden);
    app.models
        .tick(&mut app.backend, &app.typed_config, 402_000);
    app.sync_model_visibility();
    assert!(app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| entry.hidden));
}

#[test]
fn media_skip_gap_keeps_dock_entry_visible_without_hide_transition() {
    let mut app = app("media-skip-gap");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.router.note_geometry_commit(-1000.0);
    let playing = serde_json::json!({"event": [{
        "playing": true,
        "noPlayer": false,
        "positionUs": 0,
        "lengthUs": 180_000_000,
        "player": "chromium",
        "title": "Song",
        "artist": "Artist",
        "sampledAtUs": 1_000_000
    }]});
    let absent = serde_json::json!({"event": [{
        "playing": false,
        "noPlayer": true,
        "positionUs": 0,
        "lengthUs": 0,
        "player": "",
        "title": "",
        "artist": "",
        "sampledAtUs": 2_000_000
    }]});
    app.models
        .apply_media_update(&playing, &app.typed_config, 1_000.0);
    app.sync_model_visibility();
    app.row.settle_animations();
    assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));

    app.models
        .apply_media_update(&absent, &app.typed_config, 2_000.0);
    app.host_now_ms = 2_000;
    let settled = app.sync_model_visibility();
    app.apply_route_events(settled, 2_000.0);
    assert!(!app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
    app.models.apply_media_update(
        &serde_json::json!({"event": [{
            "playing": true,
            "noPlayer": false,
            "positionUs": 0,
            "lengthUs": 200_000_000,
            "player": "chromium",
            "title": "Next",
            "artist": "Artist",
            "sampledAtUs": 2_400_000
        }]}),
        &app.typed_config,
        2_400.0,
    );
    app.host_now_ms = 2_400;
    let settled = app.sync_model_visibility();
    app.apply_route_events(settled, 2_400.0);
    assert!(app.models.media.hide_deadline_ms.is_none());
    assert!(!app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));

    app.models
        .apply_media_update(&absent, &app.typed_config, 3_000.0);
    app.models.tick(&mut app.backend, &app.typed_config, 3_999);
    app.host_now_ms = 3_999;
    app.sync_model_visibility();
    assert!(!app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| !entry.hidden));
    app.models.tick(&mut app.backend, &app.typed_config, 4_000);
    app.host_now_ms = 4_000;
    let settled = app.sync_model_visibility();
    app.apply_route_events(settled, 4_000.0);
    assert!(app.models.media.hidden);
    assert!(app.row.entry("media").is_some_and(|entry| entry.hidden));
}

#[test]
fn closed_media_progress_quantizes_pill_invalidations_and_hidden_skips_ticks() {
    let mut app = app("media-progress");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.router.note_geometry_commit(-1000.0);
    app.models.apply_media_update(
        &serde_json::json!({"event":[{
            "playing": true,
            "noPlayer": false,
            "positionUs": 0,
            "lengthUs": 180_000_000,
            "player": "chromium",
            "title": "",
            "artist": "",
            "sampledAtUs": 1_000_000
        }]}),
        &app.typed_config,
        1_000.0,
    );
    app.sync_model_visibility();
    app.row.settle_animations();
    for deadline in app.backend_poll_deadlines.values_mut() {
        *deadline = 100_000;
    }
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.models.media.visible);
    assert!(!app.models.media.panel_open);
    assert_eq!(app.models.media.progress_next_ms, Some(2_000.0));

    let before = app.scene_window_fingerprints();
    let refreshes = app.sample_refresh_count;
    for now in (1_050..=1_950).step_by(50) {
        app.tick_with_clock(now, Some(DialTime::fixed(8, 0, 0)));
    }
    assert_eq!(app.sample_refresh_count, refreshes);
    assert_eq!(app.scene_window_fingerprints(), before);

    app.tick_with_clock(2_000, Some(DialTime::fixed(8, 0, 0)));
    assert_eq!(app.models.media.progress_next_ms, Some(3_000.0));
    assert_ne!(app.scene_window_fingerprints()[0].1, before[0].1);

    app.models.media.hidden = true;
    app.sync_model_visibility();
    app.row.settle_animations();
    app.refresh_live_samples();
    app.tick_with_clock(2_100, Some(DialTime::fixed(8, 0, 0)));
    assert!(!app.models.media.visible);
    assert!(app.models.media.progress_next_ms.is_none());
}

#[test]
fn media_skip_ring_repaints_forward_backward_frames_and_settles_idle() {
    let mut app = app("media-seek-ring");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.router.note_geometry_commit(-1000.0);
    let media = |position_us: i64, playing: bool| {
        serde_json::json!({"event":[{
            "playing": playing,
            "noPlayer": false,
            "positionUs": position_us,
            "lengthUs": 100_000_000,
            "player": "chromium",
            "title": "",
            "artist": "",
            "sampledAtUs": 1_000_000
        }]})
    };
    app.models
        .apply_media_update(&media(0, true), &app.typed_config, 1_000.0);
    app.sync_model_visibility();
    app.row.settle_animations();
    for deadline in app.backend_poll_deadlines.values_mut() {
        *deadline = 100_000;
    }
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.models.media.visible);
    assert!(app.models.media.seek_motion.is_none());
    let before = app.scene_window_fingerprints();

    // Forward skip sweeps the pill ring and repaints its frames.
    app.models
        .apply_media_update(&media(30_000_000, true), &app.typed_config, 1_000.0);
    app.refresh_live_samples();
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 0, 0)));
    let forward = app.models.media.seek_motion.expect("forward skip motion");
    assert_eq!(
        forward.direction,
        crate::applet_live::MediaSeekDirection::Forward
    );
    app.tick_with_clock(1_017, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.models.media.seek_motion.is_some());
    assert_ne!(app.scene_window_fingerprints()[0].1, before[0].1);
    let mid = app.scene_window_fingerprints();
    app.tick_with_clock(1_240, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.models.media.seek_motion.is_none());
    assert_ne!(app.scene_window_fingerprints()[0].1, mid[0].1);

    // Backward skip sweeps the ring back down.
    app.models
        .apply_media_update(&media(5_000_000, true), &app.typed_config, 1_240.0);
    app.refresh_live_samples();
    app.tick_with_clock(1_240, Some(DialTime::fixed(8, 0, 0)));
    let backward = app.models.media.seek_motion.expect("backward skip motion");
    assert_eq!(
        backward.direction,
        crate::applet_live::MediaSeekDirection::Backward
    );
    let before_back = app.scene_window_fingerprints();
    app.tick_with_clock(1_257, Some(DialTime::fixed(8, 0, 0)));
    assert_ne!(app.scene_window_fingerprints()[0].1, before_back[0].1);
    app.tick_with_clock(1_480, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.models.media.seek_motion.is_none());

    // Paused after the sweep settles with no seek or playback deadline.
    app.models
        .apply_media_update(&media(5_000_000, false), &app.typed_config, 1_480.0);
    app.tick_with_clock(1_480, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.models.media.seek_motion.is_none());
    assert!(app.models.media.progress_next_ms.is_none());
    assert!(
        app.models
            .media
            .seek_deadline_ms(1_480.0, app.typed_config.timing.framerate)
            .is_none()
    );
}

#[test]
fn sample_refreshes_keep_bindings_revision_stable_until_layout_changes() {
    let mut app = app("binding-revision");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.row.settle_animations();
    app.refresh_live_samples();
    let revision = app.bindings_revision;
    let signature = app.binding_signature;

    app.models.performance.cpu = 41.0;
    app.refresh_live_samples();
    app.refresh_live_samples();
    assert_eq!(app.bindings_revision, revision);
    assert_eq!(app.binding_signature, signature);

    app.commit_position("top-left");
    app.sync_model_visibility();
    app.row.settle_animations();
    app.refresh_live_samples();
    assert_ne!(app.bindings_revision, revision);
}

#[test]
fn hidden_applet_samples_and_unused_row_fields_do_not_change_fingerprint() {
    let mut app = app("hidden-fp");
    app.apply_overflow_mode(OverflowMode::Auto);
    app.sync_model_visibility();
    app.row.set_applet_hidden("volume", true);
    app.refresh_live_samples();
    let before = app.scene_window_fingerprints();
    if let Some(volume) = app.samples.get_mut("volume") {
        volume.percent = Some(11.0);
        if let Some(live) = &mut volume.live {
            live.value = 11.0;
            live.muted = !live.muted;
        }
    }
    app.row.entry_mut("volume").unwrap().region_oh += 24.0;
    app.row.entry_mut("overflow").unwrap().region_oh += 12.0;
    app.refresh_scene_fingerprints();
    assert_eq!(app.scene_window_fingerprints(), before);
}

#[test]
fn hover_and_fade_changes_mark_only_pill_fingerprint() {
    let mut app = app("pill-only");
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.tick(100);
    let before = app.scene_window_fingerprints();
    app.clock.cursor_in_overflow = true;
    app.mark_scene_dirty();
    app.tick(110);
    let hovered = app.scene_window_fingerprints();
    assert_ne!(hovered[0].1, before[0].1);
    assert_eq!(hovered[1], before[1]);
    assert_eq!(hovered[2], before[2]);
    app.fade_out(110.0);
    app.tick(310);
    let faded = app.scene_window_fingerprints();
    assert_ne!(faded[0].1, hovered[0].1);
    assert_eq!(faded[1], before[1]);
    assert_eq!(faded[2], before[2]);
}

fn send_pointer(app: &mut DockApp, kind: PointerKind, x: f64, y: f64, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    );
}

fn send_touch(app: &mut DockApp, phase: TouchPhase, x: f64, y: f64, now_ms: u64) {
    app.handle_window_event(
        &WindowEvent::Touch {
            window: WindowId(1),
            phase,
            id: 1,
            x,
            y,
        },
        now_ms,
    );
}

fn overflow_clock_fade(app: &DockApp) -> f64 {
    let sample = app.samples.get("overflow").expect("overflow sample");
    let Some(crate::render::LiveVisual::Step(step)) = sample.visual.as_ref() else {
        panic!("overflow sample is a step visual");
    };
    match step.icon {
        crate::live::StepIcon::Overflow { clock_fade, .. } => clock_fade,
        ref other => panic!("overflow icon expected, got {other:?}"),
    }
}

fn overflow_move_glyph_fade(app: &DockApp) -> f64 {
    let sample = app.samples.get("overflow").expect("overflow sample");
    let Some(crate::render::LiveVisual::Step(step)) = sample.visual.as_ref() else {
        panic!("overflow sample is a step visual");
    };
    match step.icon {
        crate::live::StepIcon::Overflow {
            move_glyph_fade, ..
        } => move_glyph_fade,
        ref other => panic!("overflow icon expected, got {other:?}"),
    }
}

fn assert_overflow_clock_view_now(app: &DockApp, context: &str) {
    assert!(!app.row.is_move_mode(), "{context}: still in move mode");
    assert!(!app.row.is_revealed(), "{context}: overflow still revealed");
    assert!(
        app.clock.fade > 0.999,
        "{context}: clock fade {}",
        app.clock.fade
    );
    assert!(
        !app.clock_timeline.reappear_pending(),
        "{context}: clock reappear still pending"
    );
    assert!(
        app.clock_timeline.next_deadline_ms().is_none(),
        "{context}: clock fade timer still pending"
    );
    assert!(!app.clock.panel_toggled, "{context}: parked panel state");
    assert!(
        !app.clock.cursor_in_overflow,
        "{context}: parked overflow state"
    );
    assert!(
        !app.row.is_overflow_panel_open(),
        "{context}: overflow panel still open"
    );
    assert!(
        app.models.overflow.display < 3.0,
        "{context}: overflow disc still parked on the move option"
    );
    assert!(
        app.clock_deadline_ms.is_some(),
        "{context}: clock tick deadline not rearmed"
    );
    assert_eq!(
        overflow_clock_fade(app),
        1.0,
        "{context}: overflow applet is not painting the clock face"
    );
}

fn move_clock_app_with_mode(name: &str, mode: crate::state::OverflowMode) -> DockApp {
    let mut app = app(name);
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(mode);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1_000.0);
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
    app.run_step_action("overflow", 3, 1_000);
    if app.pending_move_entry.take().is_some() {
        app.row
            .settle_to_mode_settled(crate::state::OverflowMode::Hide);
        app.enter_move_mode_now(1_000, mode);
    }
    assert!(app.row.is_move_mode());
    app.tick_with_clock(1_000, Some(DialTime::fixed(8, 9, 10)));
    app.tick_with_clock(1_700, Some(DialTime::fixed(8, 9, 11)));
    assert!(app.clock.fade <= 0.001);
    app
}

fn move_clock_app(name: &str) -> DockApp {
    move_clock_app_with_mode(name, crate::state::OverflowMode::Show)
}

fn assert_overflow_clock_crossfades_and_stays(app: &mut DockApp, exit_ms: u64, context: &str) {
    assert!(!app.row.is_move_mode(), "{context}: still in move mode");
    assert!(!app.row.is_revealed(), "{context}: overflow still revealed");
    assert!(
        !app.row.is_overflow_panel_open(),
        "{context}: overflow panel still open"
    );
    assert!(
        !app.clock.panel_toggled && !app.clock.cursor_in_overflow,
        "{context}: parked overflow flags"
    );
    assert!(
        app.clock.fade < 0.01,
        "{context}: clock snapped to {}",
        app.clock.fade
    );
    let frame = app.next_deadline_ms().expect("crossfade frame deadline");
    assert!(
        frame > exit_ms && frame <= exit_ms + 32,
        "{context}: frame deadline {frame} after exit {exit_ms}"
    );
    app.tick(frame);
    assert!(
        app.clock.fade > 0.0 && app.clock.fade < 1.0,
        "{context}: crossfade did not progress: {}",
        app.clock.fade
    );
    assert!((overflow_clock_fade(app) - app.clock.fade).abs() < 0.02);
    let done = exit_ms + app.typed_config.timing.pill_anim.ceil() as u64 + 2;
    app.tick(done);
    assert_overflow_clock_view_now(app, context);
    let later = done + 700;
    app.tick(later);
    app.tick(later + app.typed_config.appearance.clock.reappear_ms.ceil() as u64 + 20);
    assert_eq!(app.clock.fade, 1.0, "{context}: clock did not stay");
    assert_eq!(overflow_clock_fade(app), 1.0);
    assert!(!app.clock_timeline.reappear_pending());
    assert!(app.router.hover_target.is_none());
    assert!(app.router.touch_press_at_ms.is_none());
}

fn touch_drag_overflow(app: &mut DockApp, x: f64, y: f64, start_ms: u64) -> u64 {
    send_touch(app, TouchPhase::Down, x, y, start_ms);
    let mut now = start_ms;
    for step in 1..=12 {
        now += 10;
        send_touch(app, TouchPhase::Motion, x, y - 60.0 * step as f64, now);
    }
    now += 10;
    send_touch(app, TouchPhase::Up, x, y - 720.0, now);
    assert!(
        app.row.move_snap_pos().is_some(),
        "touch drag dropped on a snap target"
    );
    now
}

fn continuous_point(app: &DockApp, name: &str, value: f64) -> (f64, f64) {
    let (x, _) = point_for(app, name);
    let y = crate::panels::value_to_icon_centre_y(
        &app.typed_config,
        app.row.geometry(),
        value,
        0.0,
        100.0,
    );
    (x, y)
}

fn overflow_step_point(app: &DockApp, step: f64) -> (f64, f64) {
    let count = app.models.step_emojis("overflow", &app.typed_config).len();
    let (x, _) = point_for(app, "overflow");
    let y = crate::applet_live::step_coord_for_value(
        &app.typed_config,
        app.row.geometry(),
        step,
        count,
    );
    (x, y)
}

struct ControlFake {
    name: &'static str,
    calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl tinshell_applets::domains::Domain for ControlFake {
    fn name(&self) -> &'static str {
        self.name
    }
    fn members(&self) -> &'static [&'static str] {
        match self.name {
            "volume" => &["setVolume", "setMuted", "volumeState"],
            _ => &["setScreenBrightness", "brightnessState"],
        }
    }
    fn call(
        &mut self,
        member: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        self.calls.lock().unwrap().push(serde_json::json!({
            "domain": self.name,
            "member": member,
            "args": args,
        }));
        Ok(serde_json::Value::Null)
    }
}

fn control_backend(
    calls: &std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
) -> tinshell_applets::Backend {
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(ControlFake {
        name: "volume",
        calls: calls.clone(),
    }));
    backend.register_domain(Box::new(ControlFake {
        name: "brightness",
        calls: calls.clone(),
    }));
    backend
}

#[test]
fn overflow_click_and_drag_select_steps_without_closing_on_press() {
    let mut app = volume_app("overflow-select");
    app.backend = tinshell_applets::Backend::empty();
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.set_screen_size(1440.0, 900.0);
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1000);
    let (ox, oy) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        ox,
        oy,
        1000,
    );
    assert!(app.row.is_overflow_panel_open());
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        ox,
        oy,
        1010,
    );
    assert!(app.row.is_overflow_panel_open());
    app.tick(1300);
    app.tick(1400);

    let (dx, dy) = overflow_step_point(&app, 2.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        dx,
        dy,
        1500,
    );
    assert!(app.models.pointer_drag.is_some());
    let (tx, ty) = overflow_step_point(&app, 1.0);
    send_pointer(&mut app, PointerKind::Motion, tx, ty, 1510);
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        tx,
        ty,
        1520,
    );
    assert!(app.row.is_overflow_panel_open());
    app.tick(2000);
    assert_eq!(app.state.overflow_mode(), "show");
    assert_eq!(app.pending_overflow_transition, Some(OverflowMode::Show));
    assert_eq!(app.row.mode(), OverflowMode::Auto);
    assert!(!app.live.panel.closing);
    assert!(app.row.is_overflow_panel_open());
    let (ox, oy) = point_for(&app, "overflow");
    send_pointer(&mut app, PointerKind::Motion, ox, oy, 2200);
    pointer_leave(&mut app, 2300);
    app.tick(2520);
    assert!(app.live.panel.closing);
    app.tick(2820);
    assert!(!app.row.is_overflow_panel_open());
    let mut t = 2820u64;
    for _ in 0..2_000 {
        if app.row.mode() == OverflowMode::Show && app.pending_overflow_transition.is_none() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            t += 16;
            app.tick(t);
            continue;
        };
        t = deadline.max(t + 1);
        app.tick(t);
    }
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert!(app.pending_overflow_transition.is_none());

    app.apply_overflow_mode(OverflowMode::Auto);
    app.sync_model_visibility();
    app.tick(3000);
    let (ox, oy) = point_for(&app, "overflow");
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        ox,
        oy,
        3000,
    );
    assert!(app.row.is_overflow_panel_open());
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        ox,
        oy,
        3010,
    );
    app.tick(3300);
    app.tick(3400);
    let (cx, cy) = overflow_step_point(&app, 1.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        cx,
        cy,
        3500,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        cx,
        cy,
        3510,
    );
    assert!(app.row.is_overflow_panel_open());
    app.tick(4000);
    assert_eq!(app.state.overflow_mode(), "show");
    assert_eq!(app.pending_overflow_transition, Some(OverflowMode::Show));
    assert_eq!(app.row.mode(), OverflowMode::Auto);
    assert!(!app.live.panel.closing);
    assert!(app.row.is_overflow_panel_open());
    let (ox, oy) = point_for(&app, "overflow");
    send_pointer(&mut app, PointerKind::Motion, ox, oy, 4200);
    pointer_leave(&mut app, 4300);
    app.tick(4520);
    assert!(app.live.panel.closing);
    app.tick(4820);
    assert!(!app.row.is_overflow_panel_open());
    let mut t = 4820u64;
    for _ in 0..2_000 {
        if app.row.mode() == OverflowMode::Show && app.pending_overflow_transition.is_none() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            t += 16;
            app.tick(t);
            continue;
        };
        t = deadline.max(t + 1);
        app.tick(t);
    }
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert!(app.pending_overflow_transition.is_none());
}

fn step_point(app: &DockApp, key: &str, step: f64) -> (f64, f64) {
    let count = app.models.step_emojis(key, &app.typed_config).len();
    let (x, y) = point_for(app, key);
    let coord = crate::applet_live::step_coord_for_value(
        &app.typed_config,
        app.row.geometry(),
        step,
        count,
    );
    match app.row.geometry().grow_axis {
        crate::layout::Axis::Y => (x, coord),
        crate::layout::Axis::X => (coord, y),
    }
}

fn assert_step_click_visit(
    app: &mut DockApp,
    key: &str,
    selected_step: f64,
    resting: f64,
    start_ms: u64,
) -> u64 {
    let before = app.models.step_live(key).unwrap().display;
    assert!(
        (before - resting).abs() <= 0.001,
        "{key}: click visit starts on resting {resting}, got {before}"
    );
    let (x, y) = step_point(app, key, selected_step);
    send_pointer(
        app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        start_ms,
    );
    send_pointer(
        app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        start_ms + 10,
    );
    let release = start_ms + 10;
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    let snap_mid = release + (snap / 2.0).ceil() as u64;
    app.tick(snap_mid);
    let mid = app.models.step_live(key).unwrap().display;
    let (lo, hi) = (resting.min(selected_step), resting.max(selected_step));
    assert!(
        mid > lo && mid < hi,
        "{key}: click visit mid-snap {mid} not between {lo} and {hi}"
    );
    let commit = release + snap.ceil() as u64;
    app.tick(commit);
    let committed = app.models.step_live(key).unwrap();
    assert!(
        (committed.display - selected_step).abs() <= 0.001,
        "{key}: click visit did not land on {selected_step}: {}",
        committed.display
    );
    assert!(
        (committed.target - resting).abs() <= 0.001,
        "{key}: click visit target {} not resting {resting}",
        committed.target
    );
    assert!(
        committed.is_animating(),
        "{key}: click return did not animate"
    );
    let return_mid = commit + (ext / 2.0).ceil() as u64;
    app.tick(return_mid);
    let mid_return = app.models.step_live(key).unwrap().display;
    assert!(
        mid_return > lo && mid_return < hi,
        "{key}: click return mid-glide {mid_return} not between {lo} and {hi}"
    );
    let done = commit + ext.ceil() as u64;
    app.tick(done);
    let settled = app.models.step_live(key).unwrap();
    assert!((settled.display - resting).abs() <= 0.001);
    assert!((settled.target - resting).abs() <= 0.001);
    assert!(!settled.is_animating());
    done
}

fn assert_step_drag_visit(
    app: &mut DockApp,
    key: &str,
    from_step: f64,
    to_step: f64,
    resting: f64,
    start_ms: u64,
) -> u64 {
    let before = app.models.step_live(key).unwrap().display;
    assert!((before - from_step).abs() <= 0.001);
    let coord_step = if to_step > from_step {
        to_step - 0.3
    } else {
        to_step + 0.3
    };
    let (x0, y0) = step_point(app, key, from_step);
    let (x1, y1) = step_point(app, key, coord_step);
    send_pointer(
        app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x0,
        y0,
        start_ms,
    );
    send_pointer(app, PointerKind::Motion, x1, y1, start_ms + 10);
    let dragged = app.models.step_live(key).unwrap().display;
    assert!(
        (dragged - before).abs() > 0.5,
        "{key}: drag did not move disc from {before}, got {dragged}"
    );
    send_pointer(
        app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x1,
        y1,
        start_ms + 20,
    );
    let release = start_ms + 20;
    let selected = dragged.round().clamp(0.0, 3.0);
    assert!(
        (selected - to_step).abs() <= 0.001,
        "{key}: drag landed on {selected}, expected {to_step}"
    );
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    let commit = release + snap.ceil() as u64;
    app.tick(commit);
    let committed = app.models.step_live(key).unwrap();
    assert!((committed.display - selected).abs() <= 0.001);
    assert!((committed.target - resting).abs() <= 0.001);
    assert!(committed.is_animating());
    let done = commit + ext.ceil() as u64;
    app.tick(done);
    let settled = app.models.step_live(key).unwrap();
    assert!((settled.display - resting).abs() <= 0.001);
    assert!((settled.target - resting).abs() <= 0.001);
    assert!(!settled.is_animating());
    done
}

#[test]
fn all_applet_option_steps_animate_with_the_shared_eased_timeline() {
    let config = crate::config::DockConfig::default();
    let models = crate::applet_live::LiveModels::new();
    for key in [
        "performance",
        "media",
        "wifi",
        "bluetooth",
        "screengrab",
        "power",
        "keyboard",
        "lockSession",
        "overflow",
    ] {
        let count = models.step_emojis(key, &config).len();
        assert!(count >= 4, "{key} option count {count}");
        for from in 0..count {
            for to in 0..count {
                if from == to {
                    continue;
                }
                let mut snapping = crate::applet_live::StepLive::new(from);
                snapping.start_snap(to, 1_000.0, config.timing.step_snap);
                assert_eq!(snapping.display, from as f64);
                let mid = 1_000.0 + config.timing.step_snap / 2.0;
                snapping.tick(mid, &config);
                let expected = (from as f64 + to as f64) / 2.0;
                assert!(
                    (snapping.display - expected).abs() < 1e-9,
                    "{key} snap {from}->{to} mid {}",
                    snapping.display
                );
                assert!(snapping.is_animating(), "{key} snap {from}->{to} stopped");
                let commit = snapping.tick(1_000.0 + config.timing.step_snap, &config);
                assert_eq!(commit, Some(to));
                assert_eq!(snapping.display, to as f64);
                assert!(!snapping.is_animating());

                let mut external = crate::applet_live::StepLive::new(from);
                external.start_external(to, 1_000.0, config.timing.external_change);
                assert_eq!(external.display, from as f64);
                let mid = 1_000.0 + config.timing.external_change / 2.0;
                external.tick(mid, &config);
                assert!(
                    (external.display - expected).abs() < 1e-9,
                    "{key} external {from}->{to} mid {}",
                    external.display
                );
                assert!(external.is_animating());
                let commit = external.tick(1_000.0 + config.timing.external_change, &config);
                assert_eq!(commit, None);
                assert_eq!(external.display, to as f64);
                assert!(!external.is_animating());
            }
        }
    }
}

#[test]
fn pending_external_target_glides_after_snap_commit_and_drag_cancels_animation() {
    let config = crate::config::DockConfig::default();
    let mut live = crate::applet_live::StepLive::new(0);
    live.start_snap(2, 1_000.0, config.timing.step_snap);
    live.start_external(0, 1_050.0, config.timing.external_change);
    let commit = live.tick(1_000.0 + config.timing.step_snap, &config);
    assert_eq!(commit, Some(2));
    assert_eq!(live.display, 2.0);
    assert!(live.is_animating(), "external return glide did not start");
    live.tick(
        1_000.0 + config.timing.step_snap + config.timing.external_change / 2.0,
        &config,
    );
    assert!((live.display - 1.0).abs() < 1e-9);
    live.tick(
        1_000.0 + config.timing.step_snap + config.timing.external_change,
        &config,
    );
    assert_eq!(live.display, 0.0);
    assert!(!live.is_animating());

    let mut dragged = crate::applet_live::StepLive::new(0);
    dragged.start_snap(2, 1_000.0, config.timing.step_snap);
    dragged.tick(1_075.0, &config);
    dragged.drag_to(1.25);
    assert_eq!(dragged.display, 1.25);
    assert_eq!(dragged.target, 1.25);
    assert!(!dragged.is_animating());
    dragged.tick(1_125.0, &config);
    assert_eq!(dragged.display, 1.25);
}

#[test]
fn bluetooth_and_wifi_off_to_scan_glide_back_instead_of_snapping() {
    for key in ["bluetooth", "wifi"] {
        let mut app = volume_app(&format!("{key}-off-scan"));
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, key, 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some(key));
        let step = app.models.step_live(key).expect("step live");
        assert_eq!(step.display, 0.0);
        assert_eq!(step.target, 0.0);

        let (x, y) = step_point(&app, key, 2.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_410,
        );
        let after_release = app.models.step_live(key).unwrap().display;
        assert_eq!(after_release, 0.0, "{key}: release snapped the disc");
        app.tick(1_485);
        let mid_snap = app.models.step_live(key).unwrap().display;
        assert!(
            mid_snap > 0.0 && mid_snap < 2.0,
            "{key}: off->scan snap jumped to {mid_snap}"
        );
        let commit_ms = 1_410 + app.typed_config.timing.step_snap as u64;
        app.tick(commit_ms);
        let committed = app.models.step_live(key).unwrap();
        assert_eq!(committed.display, 2.0, "{key}: scan selection did not land");
        assert_eq!(committed.target, 0.0);
        assert!(
            committed.is_animating(),
            "{key}: off snap-back did not animate"
        );
        let mid_return_ms = commit_ms + app.typed_config.timing.external_change as u64 / 2;
        app.tick(mid_return_ms);
        let mid_return = app.models.step_live(key).unwrap().display;
        assert!(
            mid_return > 0.0 && mid_return < 2.0,
            "{key}: scan->off return jumped to {mid_return}"
        );
        let done_ms = commit_ms + app.typed_config.timing.external_change as u64;
        app.tick(done_ms);
        let settled = app.models.step_live(key).unwrap();
        assert_eq!(settled.display, 0.0, "{key}: off target did not settle");
        assert_eq!(settled.target, 0.0);
        assert!(
            !settled.is_animating(),
            "{key}: return glide did not finish"
        );
    }
}

#[test]
fn overflow_auto_collapses_after_hidden_applet_panel_closes() {
    let mut app = volume_app("overflow-auto-hidden-panel");
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.set_screen_size(1440.0, 900.0);
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1000);
    pointer_enter(&mut app, "overflow", 1300);
    app.tick(1700);
    assert!(app.row.is_revealed());
    let (x, y) = point_for(&app, "volume");
    send_pointer(&mut app, PointerKind::Motion, x, y, 1800);
    app.tick(2500);
    pointer_leave(&mut app, 3000);
    for step in 1..=120 {
        app.tick(3000 + step * 100);
    }
    let dbg = format!(
        "revealed={} revealing={} cursor={:?} panels={:?} deadline={:?} live_panel={:?} overflow_open={}",
        app.row.is_revealed(),
        app.row.is_revealing(),
        app.row.cursor_inside(),
        app.row.panel_open_set(),
        app.row.next_deadline_ms(15000.0),
        app.live.panel.name,
        app.row.is_overflow_panel_open(),
    );
    assert!(
        !app.panel_hub.is_open(),
        "hidden applet panel stayed open: {dbg}"
    );
    assert!(
        !app.row.is_revealed(),
        "auto reveal stayed open after hidden panel closed: {dbg}"
    );
}

#[test]
fn overflow_auto_mode_closes_after_leave_and_idle() {
    let mut app = volume_app("overflow-auto-close");
    app.backend = tinshell_applets::Backend::empty();
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.set_screen_size(1440.0, 900.0);
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1000);
    pointer_enter(&mut app, "overflow", 1300);
    app.tick(1600);
    assert!(app.row.is_overflow_panel_open());
    assert!(app.row.is_revealed());
    pointer_leave(&mut app, 2000);
    for step in 1..=200 {
        app.tick(2000 + step * 100);
    }
    let dbg = format!(
        "panel={:?} closing={} leave={:?} growth={} overflow_open={} revealed={} revealing={} keeper_cursor={:?} collapse={:?} hub={:?}",
        app.live.panel.name,
        app.live.panel.closing,
        app.live.panel.leave_deadline_ms,
        app.live.panel.growth,
        app.row.is_overflow_panel_open(),
        app.row.is_revealed(),
        app.row.is_revealing(),
        app.row.cursor_inside(),
        app.row.next_deadline_ms(10000.0),
        app.panel_hub.current(),
    );
    assert!(
        !app.row.is_overflow_panel_open(),
        "overflow panel stayed open: {dbg}"
    );
    assert!(!app.row.is_revealed(), "auto reveal stayed open");
    assert!(app.panel_hub.current().is_none());
}

fn settle_row_animations(app: &mut DockApp, mut t: u64) -> u64 {
    for _ in 0..3_000 {
        if !app.row.is_revealing() && !app.row.is_animating() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        t = deadline.max(t + 1);
        app.tick(t);
    }
    t
}

#[test]
fn tablet_mode_toggle_restores_distinct_overflow_slots() {
    for (mode, expanded) in [
        (OverflowMode::Auto, true),
        (OverflowMode::Hide, true),
        (OverflowMode::Auto, false),
    ] {
        let label = format!("{mode:?} expanded={expanded}");
        let mut app = overflow_dock_app("tablet-overflow", "top-middle", mode);
        app.models.tablet_seeded = true;
        app.models.tablet = true;
        app.sync_model_visibility();
        let mut t = settle_row_animations(&mut app, 1_000);
        app.router.note_geometry_commit(-1_000.0);
        if expanded {
            pointer_enter(&mut app, "overflow", t + 100);
            t = settle_row_animations(&mut app, t + 200);
            assert!(app.row.is_revealed(), "{label}: overflow did not reveal");
            assert!(
                app.row
                    .entry("workspaces")
                    .is_some_and(|entry| !entry.hidden),
                "{label}: workspaces hidden after reveal in tablet mode"
            );
        }
        let before_slots: Vec<(String, f64)> = app
            .row
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot))
            .collect();
        let before_spec = app.layer_specs()[0].clone();
        let before_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let before_width = (before_alloc.1 - before_alloc.0).round() as u32;
        let before_revision = app.bindings_revision;
        let before_fingerprints = app.scene_window_fingerprints();
        app.models.tablet = false;
        app.sync_model_visibility();
        t = settle_row_animations(&mut app, t + 100);
        if expanded {
            assert!(
                app.row.is_revealed(),
                "{label}: tablet deactivation collapsed the reveal immediately"
            );
            for name in ["workspaces", "keyboard"] {
                let entry = app.row.entry(name).expect(name);
                assert!(
                    !entry.hidden,
                    "{label}: {name} vanished before overflow collapse"
                );
            }
            assert_eq!(
                app.layer_specs()[0].wire_size(),
                before_spec.wire_size(),
                "{label}: tablet deactivation resized the pill in one frame"
            );
            assert_eq!(
                app.layer_specs()[0].margins,
                before_spec.margins,
                "{label}: tablet deactivation moved the pill in one frame"
            );
            for (name, slot) in &before_slots {
                if let Some(entry) = app.row.entry(name) {
                    assert!(
                        (entry.slot - *slot).abs() < 0.001,
                        "{label}: {name} slot jumped on tablet deactivation"
                    );
                }
            }
        } else {
            for name in ["workspaces", "keyboard"] {
                assert!(
                    app.row.entry(name).is_some_and(|entry| entry.hidden),
                    "{label}: {name} stayed visible while collapsed in laptop mode"
                );
            }
        }
        let overflow_slot = app.row.entry("overflow").unwrap().slot;
        let mut seen: Vec<(f64, String)> = Vec::new();
        for entry in app.row.entries() {
            if entry.hidden || entry.name == "overflow" {
                continue;
            }
            assert!(
                (entry.slot - overflow_slot).abs() >= 0.5,
                "{label}: {} stacked on overflow slot",
                entry.name
            );
            for (slot, other) in &seen {
                assert!(
                    (entry.slot - *slot).abs() >= 0.5,
                    "{label}: {} stacked on {other} slot {slot}",
                    entry.name
                );
            }
            seen.push((entry.slot, entry.name.clone()));
        }

        if expanded {
            let leave_ms = t + 100;
            pointer_leave(&mut app, leave_ms);
            let mut now = leave_ms;
            for _ in 0..3000 {
                if !app.row.is_revealed() && app.row.is_revealing() {
                    break;
                }
                let Some(deadline) = app.next_deadline_ms() else {
                    break;
                };
                now = deadline.max(now + 1);
                app.tick(now);
            }
            assert!(!app.row.is_revealed(), "{label}: overflow did not collapse");
            assert!(app.row.is_revealing(), "{label}: collapse had no animation");
            if mode == OverflowMode::Hide {
                for _ in 0..4000 {
                    if !app.row.is_revealing() && !app.row.is_animating() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                }
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} stayed visible after collapse"
                    );
                }
            } else {
                for _ in 0..4000 {
                    if !app.row.is_revealing() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                    if app.row.is_revealing() {
                        assert!(
                            !app.row.is_overflow_transitioning(),
                            "{label}: tablet movement started before collapse finished"
                        );
                        for name in ["workspaces", "keyboard"] {
                            let entry = app.row.entry(name).expect(name);
                            assert!(!entry.hidden, "{label}: {name} vanished during collapse");
                            assert!(
                                !entry.suppressed,
                                "{label}: {name} suppressed during collapse"
                            );
                            let slot = before_slots.iter().find(|(key, _)| key == name).unwrap().1;
                            assert!(
                                (entry.slot - slot).abs() < 0.001,
                                "{label}: {name} moved during collapse"
                            );
                        }
                    }
                }
                assert!(
                    app.row.is_overflow_transitioning(),
                    "{label}: tablet movement did not start after collapse"
                );
                assert!(app.row.blocks_interaction());
                let mut saw_eclipse = false;
                for _ in 0..4000 {
                    if !app.row.is_overflow_transitioning() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                    if app.row.transition_occluder_slot().is_some() {
                        saw_eclipse = true;
                    }
                    if app.row.is_overflow_transitioning() {
                        for name in ["workspaces", "keyboard"] {
                            let entry = app.row.entry(name).expect(name);
                            let slot = before_slots.iter().find(|(key, _)| key == name).unwrap().1;
                            assert!(
                                (entry.slot - slot).abs() < 0.001,
                                "{label}: {name} moved while leaving through the eclipse"
                            );
                        }
                    }
                }
                assert!(saw_eclipse, "{label}: deactivation used eclipse sweep");
                assert!(!app.row.blocks_interaction());
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} stayed visible after collapse"
                    );
                }
            }
            t = now;
        }
        let shrunk_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let shrunk_width = (shrunk_alloc.1 - shrunk_alloc.0).round() as u32;
        let min_delta = (2.0
            * (app.typed_config.layout.icon_size + app.typed_config.layout.spacing))
            .round() as u32;
        assert!(
            before_width >= shrunk_width + min_delta,
            "{label}: allocation width {before_width} -> {shrunk_width}, expected at least {min_delta} shrink"
        );
        assert_eq!(
            app.layer_specs()[0].wire_size().0,
            shrunk_width,
            "{label}: pill layer did not shrink to the new allocation"
        );
        assert_eq!(
            app.router.band_len.round() as u32,
            shrunk_width,
            "{label}: router band did not shrink to the new allocation"
        );
        assert_ne!(
            app.bindings_revision, before_revision,
            "{label}: bindings revision did not change after band shrink"
        );
        assert_ne!(
            app.scene_window_fingerprints(),
            before_fingerprints,
            "{label}: window fingerprints did not recompute after band shrink"
        );
        assert!(
            app.layer_specs()[0].margins != before_spec.margins
                || app.layer_specs()[0].wire_size() != before_spec.wire_size(),
            "{label}: layer geometry did not recompute after shrink"
        );

        app.models.tablet = true;
        app.sync_model_visibility();
        t = settle_row_animations(&mut app, t + 100);
        app.router.note_geometry_commit(-1_000.0);
        if expanded {
            pointer_enter(&mut app, "overflow", t + 100);
            t = settle_row_animations(&mut app, t + 200);
            assert!(app.row.is_revealed(), "{label}: reveal did not reopen");
        }
        for name in ["workspaces", "keyboard"] {
            let entry = app.row.entry(name).expect(name);
            if expanded || !app.row.effective_hidden(name) {
                assert!(
                    !entry.hidden,
                    "{label}: {name} did not return after tablet mode"
                );
            }
        }
        let overflow_slot = app.row.entry("overflow").unwrap().slot;
        let mut seen: Vec<(f64, String)> = Vec::new();
        for entry in app.row.entries() {
            if entry.hidden || entry.name == "overflow" {
                continue;
            }
            assert!(
                (entry.slot - overflow_slot).abs() >= 0.5,
                "{label}: laptop->tablet {} returned on overflow slot",
                entry.name
            );
            for (slot, other) in &seen {
                assert!(
                    (entry.slot - *slot).abs() >= 0.5,
                    "{label}: laptop->tablet {} stacked on {other} slot {slot}",
                    entry.name
                );
            }
            seen.push((entry.slot, entry.name.clone()));
        }
        let restored_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        assert_eq!(
            (restored_alloc.1 - restored_alloc.0).round() as u32,
            before_width,
            "{label}: tablet mode did not restore the allocation width"
        );
        let _ = t;
    }
}

#[test]
fn tablet_deactivation_animates_out_only_when_overflow_collapses() {
    let mut app = overflow_dock_app("tablet-collapse-anim", "top-middle", OverflowMode::Hide);
    app.models.tablet_seeded = true;
    app.models.tablet = true;
    app.sync_model_visibility();
    let mut now = settle_row_animations(&mut app, 1_000);
    app.router.note_geometry_commit(-1_000.0);
    pointer_enter(&mut app, "overflow", now + 100);
    now = settle_row_animations(&mut app, now + 200);
    assert!(app.row.is_revealed());
    let start_slots: Vec<(String, f64)> = app
        .row
        .entries()
        .iter()
        .map(|entry| (entry.name.clone(), entry.slot))
        .collect();
    let before_spec = app.layer_specs()[0].clone();
    let before_alloc = app
        .row
        .allocation_band(app.typed_config.layout.icon_size)
        .unwrap();
    let before_width = (before_alloc.1 - before_alloc.0).round() as u32;
    let before_revision = app.bindings_revision;
    let before_fingerprints = app.scene_window_fingerprints();
    app.models.tablet = false;
    app.sync_model_visibility();
    now = settle_row_animations(&mut app, now + 100);
    assert!(app.row.is_revealed());
    assert_eq!(app.layer_specs()[0].wire_size(), before_spec.wire_size());
    assert_eq!(app.layer_specs()[0].margins, before_spec.margins);
    for name in ["workspaces", "keyboard"] {
        let entry = app.row.entry(name).expect(name);
        assert!(!entry.hidden, "{name}: vanished while overflow expanded");
        assert_eq!(
            entry.slot,
            start_slots.iter().find(|(key, _)| key == name).unwrap().1,
            "{name}: slot jumped while overflow expanded"
        );
    }

    pointer_leave(&mut app, now + 100);
    now += 100;
    for _ in 0..3000 {
        if !app.row.is_revealed() && app.row.is_revealing() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        now = deadline.max(now + 1);
        app.tick(now);
    }
    assert!(!app.row.is_revealed());
    assert!(app.row.is_revealing(), "collapse animation did not start");
    let start_slot = app.row.entry("workspaces").unwrap().slot;
    let mut frames: Vec<f64> = Vec::new();
    let mut saw_occluder = false;
    for _ in 0..800 {
        if !app.row.is_revealing() && !app.row.is_animating() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        now = deadline.max(now + 1);
        app.tick(now);
        if app.row.transition_occluder_slot().is_some() {
            saw_occluder = true;
        }
        if let Some(entry) = app.row.entry("workspaces")
            && !entry.hidden
        {
            frames.push(entry.slot);
        }
    }
    assert!(
        frames.len() >= 2,
        "tablet applet reverse animation had only {} frames: {frames:?}",
        frames.len()
    );
    assert!(
        saw_occluder,
        "tablet applet collapse must rely on the eclipse occluder"
    );
    assert!(
        frames.iter().any(|slot| (slot - start_slot).abs() > 0.5),
        "tablet applet did not glide out during collapse: {frames:?}"
    );
    assert!(
        app.row
            .entry("workspaces")
            .is_some_and(|entry| entry.hidden),
        "tablet applet did not finish hidden after collapse"
    );
    assert!(
        app.row.entry("keyboard").is_some_and(|entry| entry.hidden),
        "keyboard applet did not finish hidden after collapse"
    );
    let after_alloc = app
        .row
        .allocation_band(app.typed_config.layout.icon_size)
        .unwrap();
    let after_width = (after_alloc.1 - after_alloc.0).round() as u32;
    let min_delta = (2.0 * (app.typed_config.layout.icon_size + app.typed_config.layout.spacing))
        .round() as u32;
    assert!(
        before_width >= after_width + min_delta,
        "pill allocation did not shrink after tablet applets collapsed: {before_width} -> {after_width}"
    );
    assert_eq!(app.layer_specs()[0].wire_size().0, after_width);
    assert_eq!(app.router.band_len.round() as u32, after_width);
    assert_ne!(app.bindings_revision, before_revision);
    assert_ne!(app.scene_window_fingerprints(), before_fingerprints);
    assert!(
        app.layer_specs()[0].wire_size() != before_spec.wire_size()
            || app.layer_specs()[0].margins != before_spec.margins,
        "pill layer geometry did not recompute after shrink"
    );
}

fn painted_alpha_span(app: &mut DockApp) -> (u32, u32, u32, u32) {
    let (width, height) = app.layer_specs()[0].wire_size();
    let surface = app.render_window("pill", width, height, 1.0).unwrap();
    let stride = surface.stride() as usize;
    let surface_width = surface.width() as usize;
    let surface_height = surface.height() as usize;
    let mut min_x = u32::MAX;
    let mut max_x = 0u32;
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    surface
        .with_data(|data| {
            for y in 0..surface_height {
                for x in 0..surface_width {
                    if data[y * stride + x * 4 + 3] > 0 {
                        min_x = min_x.min(x as u32);
                        max_x = max_x.max(x as u32);
                        min_y = min_y.min(y as u32);
                        max_y = max_y.max(y as u32);
                    }
                }
            }
        })
        .unwrap();
    (min_x, max_x, min_y, max_y)
}

fn expected_visible_span(app: &DockApp) -> (f64, f64) {
    let icon = app.typed_config.layout.icon_size;
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    for entry in app.row.entries() {
        if entry.hidden {
            continue;
        }
        let local = entry.slot - app.router.band_start;
        start = start.min(local);
        end = end.max(local + icon);
    }
    (start, end)
}

#[test]
fn tablet_applet_collapse_settles_compact_pill_backdrop_and_input_region() {
    let mut app = overflow_dock_app("tablet-pill-shrink", "top-middle", OverflowMode::Auto);
    app.models.tablet_seeded = true;
    app.models.tablet = true;
    app.sync_model_visibility();
    let mut t = settle_row_animations(&mut app, 1_000);
    app.router.note_geometry_commit(-1_000.0);
    pointer_enter(&mut app, "overflow", t + 100);
    t = settle_row_animations(&mut app, t + 200);
    assert!(app.row.is_revealed());

    app.models.tablet = false;
    app.sync_model_visibility();
    t = settle_row_animations(&mut app, t + 100);
    assert!(app.row.is_revealed(), "tablet change collapsed reveal");
    pointer_leave(&mut app, t + 100);
    let mut now = t + 100;
    for _ in 0..3000 {
        if !app.row.is_revealed() && app.row.is_revealing() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        now = deadline.max(now + 1);
        app.tick(now);
    }
    assert!(!app.row.is_revealed());
    for _ in 0..4000 {
        if !app.row.is_revealing() && !app.row.is_animating() {
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        now = deadline.max(now + 1);
        app.tick(now);
    }
    assert!(!app.row.is_revealing() && !app.row.is_animating());
    for name in ["workspaces", "keyboard"] {
        assert!(
            app.row.entry(name).is_some_and(|entry| entry.hidden),
            "{name} still visible after collapse"
        );
    }

    let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
    for entry in app.row.entries() {
        if entry.name != "overflow" && entry.hidden {
            continue;
        }
        let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
        assert!(
            (entry.slot - target).abs() < 0.001,
            "{} settled at {} instead of compact slot {target}",
            entry.name,
            entry.slot
        );
    }

    let layer_width = app.layer_specs()[0].wire_size().0;
    let (start, end) = expected_visible_span(&app);
    let expected_width = end - start;
    assert!(
        expected_width
            + (app.typed_config.layout.icon_size + app.typed_config.layout.spacing) * 2.0
            < f64::from(layer_width),
        "allocation band must keep the preallocated reveal envelope"
    );
    let (min_x, max_x, _, _) = painted_alpha_span(&mut app);
    assert!(
        (min_x as f64 - start).abs() <= 2.0,
        "painted pill starts at {min_x}, expected {start}"
    );
    assert!(
        (max_x as f64 + 1.0 - end).abs() <= 2.0,
        "painted pill ends at {max_x}, expected {end}"
    );
    let painted_width = f64::from(max_x + 1 - min_x);
    assert!(
        (painted_width - expected_width).abs() <= 2.0,
        "painted pill kept stale tablet gap: width {painted_width}, expected {expected_width}"
    );

    let region = app.router.input_region(&app.row, &app.typed_config);
    let min_region = region
        .rects()
        .iter()
        .map(|rect| rect.x)
        .min()
        .expect("input region rects");
    let max_region = region
        .rects()
        .iter()
        .map(|rect| rect.x + rect.width)
        .max()
        .expect("input region rects");
    assert!(
        (min_region as f64 - start).abs() <= 2.0,
        "input region starts at {min_region}, expected {start}"
    );
    assert!(
        (max_region as f64 - end).abs() <= 2.0,
        "input region ends at {max_region}, expected {end}"
    );
}

#[test]
fn laptop_to_tablet_keeps_original_deferred_reveal_behaviour() {
    for expanded in [false, true] {
        let label = format!("expanded={expanded}");
        let mut app = overflow_dock_app("laptop-tablet-baseline", "top-middle", OverflowMode::Auto);
        app.models.tablet_seeded = true;
        app.models.tablet = false;
        app.sync_model_visibility();
        let mut t = settle_row_animations(&mut app, 1_000);
        app.router.note_geometry_commit(-1_000.0);
        if expanded {
            pointer_enter(&mut app, "overflow", t + 100);
            t = settle_row_animations(&mut app, t + 200);
            assert!(app.row.is_revealed(), "{label}: reveal did not open");
        }
        let before: Vec<(String, f64, bool)> = app
            .row
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
            .collect();
        app.models.tablet = true;
        app.sync_model_visibility();
        t = settle_row_animations(&mut app, t + 100);
        if expanded {
            assert!(
                app.row.is_revealed(),
                "{label}: reveal closed on tablet change"
            );
            for name in ["workspaces", "keyboard"] {
                assert!(
                    app.row.entry(name).is_some_and(|entry| entry.hidden),
                    "{label}: {name} restored immediately while revealed"
                );
            }
            for (name, slot, hidden) in &before {
                let entry = app.row.entry(name).expect(name);
                assert_eq!(entry.hidden, *hidden, "{label}: {name} hidden state moved");
                assert!(
                    (entry.slot - *slot).abs() < 0.001,
                    "{label}: {name} slot moved while revealed"
                );
            }
            assert!(!app.row.is_animating(), "{label}: reveal restore animated");
            let mut now = t + 100;
            app.clear_hover_state(now as f64);
            app.close_overflow_panel(now as f64);
            for _ in 0..3000 {
                if !app.row.is_revealed() && !app.row.is_revealing() && !app.row.is_animating() {
                    break;
                }
                let Some(deadline) = app.next_deadline_ms() else {
                    break;
                };
                now = deadline.max(now + 1);
                app.tick(now);
            }
            assert!(
                !app.row.is_revealed(),
                "{label}: reveal did not collapse revealed={} overflow_panel={} live={:?} auto_dl={:?} collapse_dl={} now={now} cursor={:?} touch={:?}",
                app.row.is_revealed(),
                app.row.is_overflow_panel_open(),
                app.live.panel.name,
                app.panel_auto_close.deadline_ms(),
                app.row.has_collapse_deadline(),
                app.row.cursor_inside(),
                app.touch_holds
            );
            assert!(
                !app.row.is_animating(),
                "{label}: pending restore did not settle"
            );
        }
        for name in ["workspaces", "keyboard"] {
            let entry = app.row.entry(name).expect(name);
            assert!(
                !entry.hidden,
                "{label}: {name} did not return once collapsed"
            );
        }
        let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
        let overflow_slot = offsets["overflow"];
        let mut seen: Vec<(f64, String)> = Vec::new();
        for entry in app.row.entries() {
            if entry.hidden {
                continue;
            }
            let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
            assert!(
                (entry.slot - target).abs() < 0.001,
                "{label}: {} settled at {} instead of {target}",
                entry.name,
                entry.slot
            );
            if entry.name != "overflow" {
                assert!(
                    (entry.slot - overflow_slot).abs() >= 0.5,
                    "{label}: {} stacked on overflow slot",
                    entry.name
                );
                for (slot, other) in &seen {
                    assert!(
                        (entry.slot - *slot).abs() >= 0.5,
                        "{label}: {} stacked on {other}",
                        entry.name
                    );
                }
                seen.push((entry.slot, entry.name.clone()));
            }
        }
    }
}

fn laptop_tablet_frame_app(name: &str, position: &str) -> DockApp {
    let mut app = overflow_dock_app(name, position, OverflowMode::Auto);
    app.models.tablet_seeded = true;
    app.models.tablet = false;
    app.models.wifi.hidden = false;
    app.models.media.hidden = false;
    app.models.bluetooth.hidden = true;
    app.models.screengrab.hidden = true;
    app.schedule_all_polls(0);
    for deadline in app.backend_poll_deadlines.values_mut() {
        *deadline = 1_000_000_000;
    }
    app.sync_model_visibility();
    app
}

fn configured_pill_bridge(app: &mut DockApp) -> (WindowBridge, FramePresenter, WindowId, u32, u32) {
    let mut bridge = WindowBridge::new(1.0);
    let mut presenter = FramePresenter::new();
    bridge.sync(&mut presenter, app).unwrap();
    let pill = bridge.window_id("pill").unwrap();
    let (width, height) = app.layer_specs()[0].wire_size();
    presenter.configure(pill, width, height);
    bridge
        .handle_event(
            &mut presenter,
            app,
            &WindowEvent::Configure {
                window: pill,
                width,
                height,
            },
        )
        .unwrap();
    assert_eq!(bridge.present_dirty(&mut presenter, app).unwrap(), 1);
    presenter.frames.clear();
    presenter.attempts.clear();
    presenter.duplicate_attempts = 0;
    (bridge, presenter, pill, width, height)
}

fn mark_presenter_fingerprint_dirty(
    app: &DockApp,
    bridge: &mut WindowBridge,
    last: &mut BTreeMap<&'static str, u64>,
) {
    for (key, fingerprint) in app.scene_window_fingerprints() {
        if last.insert(key, fingerprint) != Some(fingerprint)
            && let Some(window) = bridge.window_id(key)
        {
            bridge.mark_window_dirty(window);
        }
    }
}

#[test]
fn laptop_to_tablet_waits_for_pill_extent_then_animates_with_shared_leave_animation() {
    for position in ["top-left", "bottom-middle", "top-right", "left-top"] {
        let label = position;
        let mut app = laptop_tablet_frame_app("laptop-tablet-extent", position);
        let mut t = settle_row_animations(&mut app, 1_000);
        let (mut bridge, mut presenter, pill, w0, h0) = configured_pill_bridge(&mut app);
        let before: Vec<(String, f64, bool)> = app
            .row
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
            .collect();
        app.models.tablet = true;
        t += 16;
        app.tick(t);
        assert!(
            app.row.has_deferred_reconcile(),
            "{label}: restore was not staged for resize"
        );
        assert!(
            !app.row.is_animating(),
            "{label}: animation started before pill configure"
        );
        for (name, slot, hidden) in &before {
            let entry = app.row.entry(name).expect(name);
            assert_eq!(entry.hidden, *hidden, "{label}: {name} hidden state moved");
            assert!(
                (entry.slot - *slot).abs() < 0.001,
                "{label}: {name} slot moved before configure"
            );
        }
        let (w1, h1) = app.layer_specs()[0].wire_size();
        assert_ne!((w0, h0), (w1, h1), "{label}: allocation did not grow");
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(
            presenter.take_configured(),
            vec![(pill, w1, h1)],
            "{label}: expected one pill resize"
        );
        assert_eq!(
            bridge.present_dirty(&mut presenter, &mut app).unwrap(),
            0,
            "{label}: presented before configure"
        );
        for _ in 0..2 {
            t += 16;
            app.tick(t);
            assert!(app.row.has_deferred_reconcile());
            assert!(!app.row.is_animating());
            for name in ["workspaces", "keyboard"] {
                assert!(
                    app.row.entry(name).is_some_and(|entry| entry.hidden),
                    "{label}: {name} appeared before configure"
                );
            }
            bridge.sync(&mut presenter, &app).unwrap();
            assert!(presenter.take_configured().is_empty());
            assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        }
        presenter.configure(pill, w1, h1);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: pill,
                    width: w1,
                    height: h1,
                },
            )
            .unwrap();
        assert!(
            app.row.is_animating(),
            "{label}: restore did not start on configure"
        );
        for name in ["workspaces", "keyboard"] {
            let entry = app.row.entry(name).expect(name);
            assert!(entry.hidden);
        }
        let restore_offsets = app.row.compute_offsets_for(app.row.geometry(), false);
        let slide = app
            .row
            .entries()
            .iter()
            .find(|entry| {
                entry.name != "overflow"
                    && !entry.hidden
                    && (entry.slot - restore_offsets[&entry.name]).abs() > 0.5
            })
            .map(|entry| (entry.name.clone(), entry.slot, restore_offsets[&entry.name]));
        let duration =
            app.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
        let max_frames =
            ((4.0 * duration / 1_000.0) * app.typed_config.timing.framerate).ceil() as usize + 400;
        let settle_limit = t + (4.0 * duration) as u64 + 5_000;
        let mut saw_slide = false;
        let mut saw_occluder = false;
        let mut saw_revealed = false;
        let mut presented = 0usize;
        let mut last_fingerprints: BTreeMap<&'static str, u64> = BTreeMap::new();
        mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
        for frame in 0..max_frames {
            bridge.sync(&mut presenter, &app).unwrap();
            if bridge.present_dirty(&mut presenter, &mut app).unwrap() > 0 {
                presented += 1;
                let (_, fw, fh, _, _) = presenter.frames.last().cloned().unwrap();
                assert_eq!(
                    (fw, fh),
                    (w1, h1),
                    "{label}: frame presented at wrong extent"
                );
            }
            if app.row.transition_occluder_slot().is_some() {
                saw_occluder = true;
            }
            if !app.row.entry("workspaces").unwrap().hidden {
                saw_revealed = true;
            }
            if let Some((name, slide_start, slide_target)) = &slide {
                let slide_slot = app.row.entry(name).unwrap().slot;
                if (slide_slot - *slide_start).abs() > 0.5
                    && (slide_slot - *slide_target).abs() > 0.5
                {
                    saw_slide = true;
                }
            }
            if !app.row.is_animating() && !app.row.is_revealing() {
                break;
            }
            t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
            app.tick(t);
            mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
            assert!(t < settle_limit, "{label}: restore did not settle");
            assert!(frame + 1 < max_frames, "{label}: restore did not settle");
        }
        assert!(presented >= 2, "{label}: restore frames {presented}");
        assert!(saw_occluder, "{label}: tablet reveal uses eclipse occluder");
        assert!(saw_revealed, "{label}: tablet applets reveal during sweep");
        if slide.is_some() {
            assert!(
                saw_slide,
                "{label}: staying applets migrate with pill growth"
            );
        }
        for name in ["workspaces", "keyboard"] {
            let entry = app.row.entry(name).expect(name);
            assert!(!entry.hidden && !entry.suppressed, "{label}: {name} hidden");
        }
        let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
        for entry in app.row.entries() {
            if entry.hidden {
                continue;
            }
            let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
            assert!(
                (entry.slot - target).abs() < 0.001,
                "{label}: {} settled at {} instead of {target}",
                entry.name,
                entry.slot
            );
        }
    }
}

#[test]
fn laptop_to_tablet_expanded_waits_for_extent_and_restores_cleanly() {
    for position in ["top-left", "bottom-middle", "top-right"] {
        for collapse_before_configure in [false, true] {
            let label = format!("{position} preconfigure={collapse_before_configure}");
            let mut app = laptop_tablet_frame_app("laptop-tablet-expanded", position);
            let mut t = settle_row_animations(&mut app, 1_000);
            let (mut bridge, mut presenter, pill, w0, h0) = configured_pill_bridge(&mut app);
            app.router.note_geometry_commit(-1_000.0);
            pointer_enter(&mut app, "overflow", t + 100);
            t = settle_row_animations(&mut app, t + 200);
            assert!(app.row.is_revealed(), "{label}: reveal did not open");
            let before: Vec<(String, f64, bool)> = app
                .row
                .entries()
                .iter()
                .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
                .collect();
            app.models.tablet = true;
            t += 16;
            app.tick(t);
            assert!(app.row.is_revealed(), "{label}: toggle closed reveal");
            assert!(
                app.row.has_pending_visible(),
                "{label}: pending restore missing"
            );
            assert!(
                !app.row.is_animating(),
                "{label}: animation started while revealed"
            );
            for (name, slot, hidden) in &before {
                let entry = app.row.entry(name).expect(name);
                assert_eq!(entry.hidden, *hidden, "{label}: {name} hidden state moved");
                assert!(
                    (entry.slot - *slot).abs() < 0.001,
                    "{label}: {name} slot moved while revealed"
                );
            }
            let (w1, h1) = app.layer_specs()[0].wire_size();
            assert_ne!((w0, h0), (w1, h1), "{label}: allocation did not grow");
            bridge.sync(&mut presenter, &app).unwrap();
            assert_eq!(
                presenter.take_configured(),
                vec![(pill, w1, h1)],
                "{label}: expected one pill resize"
            );
            assert_eq!(
                bridge.present_dirty(&mut presenter, &mut app).unwrap(),
                0,
                "{label}: presented before configure"
            );
            let mut now = t + 100;
            if collapse_before_configure {
                app.clear_hover_state(now as f64);
                app.close_overflow_panel(now as f64);
                for _ in 0..3000 {
                    if app.row.has_deferred_reconcile() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                }
                assert!(
                    app.row.has_deferred_reconcile(),
                    "{label}: collapse did not defer restore animation"
                );
                assert!(!app.row.is_animating(), "{label}: restored early");
                for name in ["workspaces", "keyboard"] {
                    assert!(
                        app.row.entry(name).is_some_and(|entry| entry.hidden),
                        "{label}: {name} appeared before configure"
                    );
                }
                presenter.configure(pill, w1, h1);
                bridge
                    .handle_event(
                        &mut presenter,
                        &mut app,
                        &WindowEvent::Configure {
                            window: pill,
                            width: w1,
                            height: h1,
                        },
                    )
                    .unwrap();
                assert!(
                    app.row.is_animating(),
                    "{label}: restore did not start on configure"
                );
                t = now;
            } else {
                for _ in 0..2 {
                    t += 16;
                    app.tick(t);
                    assert!(!app.row.is_animating(), "{label}: animated early");
                    for name in ["workspaces", "keyboard"] {
                        assert!(
                            app.row.entry(name).is_some_and(|entry| entry.hidden),
                            "{label}: {name} restored while revealed"
                        );
                    }
                }
                presenter.configure(pill, w1, h1);
                bridge
                    .handle_event(
                        &mut presenter,
                        &mut app,
                        &WindowEvent::Configure {
                            window: pill,
                            width: w1,
                            height: h1,
                        },
                    )
                    .unwrap();
                assert!(
                    !app.row.is_animating(),
                    "{label}: revealed restore animated"
                );
                now = t + 100;
                app.clear_hover_state(now as f64);
                app.close_overflow_panel(now as f64);
                for _ in 0..3000 {
                    if app.row.is_animating() && !app.row.is_revealed() && !app.row.is_revealing() {
                        break;
                    }
                    let Some(deadline) = app.next_deadline_ms() else {
                        break;
                    };
                    now = deadline.max(now + 1);
                    app.tick(now);
                }
                assert!(
                    app.row.is_animating(),
                    "{label}: restore did not start after collapse"
                );
                t = now;
            }
            let duration = app.typed_config.timing.pill_anim
                * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
            let max_frames = ((4.0 * duration / 1_000.0) * app.typed_config.timing.framerate).ceil()
                as usize
                + 400;
            let settle_limit = t + (4.0 * duration) as u64 + 5_000;
            let mut saw_occluder = false;
            let mut saw_revealed = false;
            let mut presented = 0usize;
            let mut last_fingerprints: BTreeMap<&'static str, u64> = BTreeMap::new();
            mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
            for frame in 0..max_frames {
                bridge.sync(&mut presenter, &app).unwrap();
                if bridge.present_dirty(&mut presenter, &mut app).unwrap() > 0 {
                    presented += 1;
                    let (_, fw, fh, _, _) = presenter.frames.last().cloned().unwrap();
                    assert_eq!((fw, fh), (w1, h1), "{label}: restore frame at wrong extent");
                }
                if app.row.transition_occluder_slot().is_some() {
                    saw_occluder = true;
                }
                if !app.row.entry("workspaces").unwrap().hidden {
                    saw_revealed = true;
                }
                if !app.row.is_revealing() && !app.row.is_animating() && !app.row.is_revealed() {
                    break;
                }
                let Some(deadline) = app.next_deadline_ms() else {
                    break;
                };
                t = deadline.max(t + 1);
                app.tick(t);
                mark_presenter_fingerprint_dirty(&app, &mut bridge, &mut last_fingerprints);
                assert!(t < settle_limit, "{label}: restore did not settle");
                assert!(frame + 1 < max_frames, "{label}: restore did not settle");
            }
            assert!(presented >= 2, "{label}: restore frames {presented}");
            assert!(
                saw_occluder,
                "{label}: tablet restore uses eclipse occluder"
            );
            assert!(saw_revealed, "{label}: tablet restore reveals during sweep");
            for name in ["workspaces", "keyboard"] {
                let entry = app.row.entry(name).expect(name);
                assert!(!entry.hidden && !entry.suppressed, "{label}: {name} hidden");
            }
            let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
            for entry in app.row.entries() {
                if entry.hidden {
                    continue;
                }
                let target = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
                assert!(
                    (entry.slot - target).abs() < 0.001,
                    "{label}: {} settled at {} instead of {target}",
                    entry.name,
                    entry.slot
                );
            }
        }
    }
}

#[test]
fn touch_tablet_deferred_overflow_collapses_and_shrinks_band() {
    for mode in [OverflowMode::Auto, OverflowMode::Hide] {
        let label = format!("touch {mode:?}");
        let mode_step = match mode {
            OverflowMode::Hide => 0.0,
            OverflowMode::Show => 1.0,
            OverflowMode::Auto => 2.0,
        };
        let mut app = overflow_dock_app("touch-tablet-shrink", "top-middle", mode);
        let touch_close_ms = crate::row::overflow_eval_duration_ms(
            app.typed_config
                .timing
                .pill_anim
                .max(app.typed_config.timing.appear_anim),
        ) + 5_000.0;
        app.typed_config.timing.touch_close_ms = touch_close_ms;
        app.panel_auto_close = crate::input::PanelAutoClose::new(
            app.typed_config.timing.tablet_close_ms,
            touch_close_ms,
        );
        app.models.tablet_seeded = true;
        app.models.tablet = true;
        app.sync_model_visibility();
        let mut now = settle_row_animations(&mut app, 1_000);
        let (ox, oy) = point_for(&app, "overflow");
        send_touch(&mut app, TouchPhase::Down, ox, oy, now + 100);
        send_touch(&mut app, TouchPhase::Up, ox, oy, now + 110);
        assert!(
            app.row.is_overflow_panel_open(),
            "{label}: touch did not open overflow"
        );
        now = settle_row_animations(&mut app, now + 200);
        assert!(app.row.is_revealed(), "{label}: overflow not revealed");
        let before_spec = app.layer_specs()[0].clone();
        let before_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let before_width = (before_alloc.1 - before_alloc.0).round() as u32;
        let before_revision = app.bindings_revision;
        let before_fingerprints = app.scene_window_fingerprints();

        app.models.tablet = false;
        app.sync_model_visibility();
        now += 100;
        app.tick(now);
        assert!(
            app.row.is_revealed(),
            "{label}: tablet change collapsed reveal"
        );
        for name in ["workspaces", "keyboard"] {
            assert!(
                app.row.entry(name).is_some_and(|entry| !entry.hidden),
                "{label}: {name} vanished before overflow collapse"
            );
        }
        assert_eq!(app.layer_specs()[0].wire_size(), before_spec.wire_size());
        assert_eq!(app.layer_specs()[0].margins, before_spec.margins);

        let (sx, sy) = step_point(&app, "overflow", mode_step);
        let tap_ms = now + 100;
        send_touch(&mut app, TouchPhase::Down, sx, sy, tap_ms);
        send_touch(&mut app, TouchPhase::Motion, sx + 1.0, sy, tap_ms + 5);
        send_touch(&mut app, TouchPhase::Up, sx + 1.0, sy, tap_ms + 10);
        assert!(
            app.row.is_overflow_panel_open(),
            "{label}: tap closed panel"
        );
        let touch_close_ms = app.typed_config.timing.touch_close_ms as u64;
        assert_eq!(
            app.panel_auto_close.deadline_ms(),
            Some((tap_ms + 10 + touch_close_ms) as f64),
            "{label}: touch tap did not rearm the close timeout"
        );
        assert!(!app.panel_auto_close.touch_held());
        now = tap_ms + 10;
        let timer_ms = now + touch_close_ms;
        app.tick(timer_ms - 1);
        assert!(
            app.row.is_overflow_panel_open(),
            "{label}: closed before touch timeout"
        );
        app.tick(timer_ms);
        let grace = app.typed_config.timing.leave_grace.ceil() as u64;
        now = timer_ms + grace;
        app.tick(now);
        assert!(
            app.live.panel.closing,
            "{label}: touch timeout did not start panel close"
        );
        assert_eq!(
            app.row.entry("workspaces").map(|entry| entry.hidden),
            Some(false)
        );
        // Touch motion while the panel is closing must not reopen it as a
        // pointer-origin panel without an auto-close timer.
        let (cx, cy) = step_point(&app, "overflow", mode_step);
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Motion,
                id: 1,
                x: cx,
                y: cy,
            },
            now + 10,
        );
        now += 10;
        let mut collapsed = false;
        let collapse_limit = timer_ms
            + 3 * crate::row::overflow_eval_duration_ms(
                app.typed_config
                    .timing
                    .pill_anim
                    .max(app.typed_config.timing.appear_anim),
            ) as u64
            + 20_000;
        for _ in 0..4000 {
            if !app.row.is_revealed()
                && !app.row.is_revealing()
                && !app.row.is_animating()
                && !app.row.is_overflow_panel_open()
                && !app.live.panel_open("overflow")
                && app.live.panel.name.is_none()
            {
                collapsed = true;
                break;
            }
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            now = deadline.max(now + 1);
            app.tick(now);
            if now > collapse_limit {
                break;
            }
        }
        assert!(
            collapsed,
            "{label}: touch overflow stuck expanded revealed={} panel_open={} live={:?} auto_dl={:?} holds={:?} cursor={:?}",
            app.row.is_revealed(),
            app.row.is_overflow_panel_open(),
            app.live.panel.name,
            app.panel_auto_close.deadline_ms(),
            app.touch_holds,
            app.row.cursor_inside()
        );
        assert!(!app.row.is_revealed(), "{label}: row stayed expanded");
        for name in ["workspaces", "keyboard"] {
            assert!(
                app.row.entry(name).is_some_and(|entry| entry.hidden),
                "{label}: {name} not removed after collapse"
            );
        }
        let after_alloc = app
            .row
            .allocation_band(app.typed_config.layout.icon_size)
            .unwrap();
        let after_width = (after_alloc.1 - after_alloc.0).round() as u32;
        let min_delta = (2.0
            * (app.typed_config.layout.icon_size + app.typed_config.layout.spacing))
            .round() as u32;
        assert!(
            before_width >= after_width + min_delta,
            "{label}: allocation width {before_width} -> {after_width}, expected at least {min_delta} shrink"
        );
        assert_eq!(app.layer_specs()[0].wire_size().0, after_width);
        assert_eq!(app.router.band_len.round() as u32, after_width);
        assert_ne!(app.bindings_revision, before_revision);
        assert_ne!(
            app.scene_window_fingerprints(),
            before_fingerprints,
            "{label}: window fingerprints did not recompute after shrink"
        );
        assert!(
            app.layer_specs()[0].wire_size() != before_spec.wire_size()
                || app.layer_specs()[0].margins != before_spec.margins,
            "{label}: layer geometry did not recompute after shrink"
        );
        assert!(app.touch_holds.is_empty());
    }
}

fn overflow_dock_app(name: &str, position: &str, mode: OverflowMode) -> DockApp {
    let mut app = app(name);
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(mode);
    app.commit_position(position);
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    app
}

fn settle_overflow_dock(app: &mut DockApp, mut t: u64, label: &str) {
    for _ in 0..2000 {
        let active = app.row.is_overflow_panel_open()
            || app.live.panel_open("overflow")
            || app.live.panel.name.is_some()
            || app.row.is_revealed()
            || app.row.is_revealing()
            || app.row.is_animating()
            || app.row.has_collapse_deadline();
        if !active {
            return;
        }
        let deadline = app.next_deadline_ms().expect("pending dock deadline");
        t = deadline.max(t + 1);
        assert!(t < 40_000, "{label}: still active at t={t}");
        app.tick(t);
    }
    panic!("{label}: overflow dock did not settle");
}

fn settle_overflow_caret(app: &mut DockApp, mut t: u64, label: &str) -> u64 {
    for _ in 0..4000 {
        let active = app.row.is_overflow_panel_open()
            || app.live.panel_open("overflow")
            || app.live.panel.name.is_some()
            || app.row.is_revealed()
            || app.row.is_revealing()
            || app.row.is_animating()
            || app.row.has_collapse_deadline();
        if !active {
            if !app.clock_timeline.reappear_pending() {
                let deadline = app.next_deadline_ms().expect("clock tick deadline");
                t = deadline.max(t + 1);
                app.tick(t);
            }
            return t;
        }
        let deadline = app.next_deadline_ms().expect("pending dock deadline");
        t = deadline.max(t + 1);
        assert!(t < 120_000, "{label}: still active at t={t}");
        app.tick(t);
    }
    panic!("{label}: overflow dock did not settle");
}

fn advance_overflow_clock_reappear(app: &mut DockApp, mut t: u64) -> u64 {
    let target = t
        + app.typed_config.appearance.clock.reappear_ms.ceil() as u64
        + app.typed_config.timing.pill_anim.ceil() as u64
        + 100;
    while t < target {
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        t = deadline.max(t + 1).min(target);
        app.tick(t);
    }
    t
}

#[test]
fn overflow_caret_display_pointer_open_and_close_rearms_clock() {
    for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
        let label = format!("pointer {mode:?}");
        let mut app = overflow_dock_app("overflow-caret-pointer", "top-right", mode);
        pointer_enter(&mut app, "overflow", 1_100);
        app.tick(1_400);
        assert!(app.row.is_overflow_panel_open(), "{label}: first open");
        pointer_leave(&mut app, 1_500);
        let t = settle_overflow_caret(&mut app, 1_500, &label);
        assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");
        assert!(
            app.clock_timeline.reappear_pending(),
            "{label}: first reappear"
        );

        let caret_ms = t + 200;
        pointer_enter(&mut app, "overflow", caret_ms);
        assert!(app.row.is_overflow_panel_open(), "{label}: reopen");
        assert!(app.clock.cursor_in_overflow, "{label}: overflow hovered");
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: Default::default(),
            },
            caret_ms + 100,
        );
        app.tick(caret_ms + 100);
        let t = settle_overflow_caret(&mut app, caret_ms + 100, &label);
        assert!(!app.row.is_revealed(), "{label}: collapsed");
        assert!(!app.clock.panel_toggled, "{label}: panel flag");
        assert!(
            !app.clock.cursor_in_overflow,
            "{label}: stale overflow hover after close"
        );
        assert!(
            app.clock_timeline.reappear_pending(),
            "{label}: clock reappear did not rearm"
        );
        let later = advance_overflow_clock_reappear(&mut app, t);
        assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
        assert!(!app.clock_timeline.reappear_pending(), "{label}: pending");
        assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
        assert!(app.clock_deadline_ms.is_some(), "{label}: clock tick");
    }
}

#[test]
fn overflow_caret_display_touch_open_auto_close_rearms_clock() {
    for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
        let label = format!("touch {mode:?}");
        let mut app = overflow_dock_app("overflow-caret-touch", "top-right", mode);
        pointer_enter(&mut app, "overflow", 1_100);
        app.tick(1_400);
        pointer_leave(&mut app, 1_500);
        let t = settle_overflow_caret(&mut app, 1_500, &label);
        assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");
        assert!(
            app.clock_timeline.reappear_pending(),
            "{label}: first reappear"
        );

        let (x, y) = point_for(&app, "overflow");
        let touch_ms = t + 200;
        send_touch(&mut app, TouchPhase::Down, x, y, touch_ms);
        send_touch(&mut app, TouchPhase::Up, x, y, touch_ms + 10);
        assert!(app.row.is_overflow_panel_open(), "{label}: touch reopen");
        let t = settle_overflow_caret(&mut app, touch_ms + 10, &label);
        assert!(!app.row.is_overflow_panel_open(), "{label}: auto closed");
        assert!(!app.row.is_revealed(), "{label}: collapsed");
        assert!(!app.clock.cursor_in_overflow, "{label}: no hover flag");
        assert!(
            app.clock_timeline.reappear_pending(),
            "{label}: clock reappear did not rearm"
        );
        let later = advance_overflow_clock_reappear(&mut app, t);
        assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
        assert!(!app.clock_timeline.reappear_pending(), "{label}: pending");
        assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
        assert!(app.clock_deadline_ms.is_some(), "{label}: clock tick");
    }
}

#[test]
fn overflow_caret_display_hidden_applet_hover_then_escape_rearms_clock() {
    for mode in [OverflowMode::Auto, OverflowMode::Hide] {
        for position in ["top-middle", "top-left"] {
            let label = format!("{position} {mode:?}");
            let mut app = overflow_dock_app("overflow-caret-hidden", position, mode);
            pointer_enter(&mut app, "overflow", 1_100);
            app.tick(1_400);
            pointer_leave(&mut app, 1_500);
            let t = settle_overflow_caret(&mut app, 1_500, &label);
            assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");

            let caret_ms = t + 200;
            pointer_enter(&mut app, "overflow", caret_ms);
            assert!(app.row.is_overflow_panel_open(), "{label}: reopen");
            let mut move_ms = caret_ms + 1;
            for _ in 0..200 {
                if !app.row.is_revealing() && !app.row.is_animating() {
                    break;
                }
                let deadline = app.next_deadline_ms().expect("reveal deadline");
                move_ms = deadline.max(move_ms + 1);
                app.tick(move_ms);
            }
            let (vx, vy) = point_for(&app, "volume");
            move_ms += 10;
            send_pointer(&mut app, PointerKind::Motion, vx, vy, move_ms);
            app.tick(move_ms + 100);
            let close_ms = move_ms + 200;
            assert!(
                app.row.cursor_inside().contains("volume")
                    || app.panel_hub.current() == Some("volume"),
                "{label}: hidden applet hover state not entered: cursor={:?} hub={:?}",
                app.row.cursor_inside(),
                app.panel_hub.current()
            );
            app.handle_window_event(
                &WindowEvent::Key {
                    window: WindowId(1),
                    keycode: 0,
                    keysym: Some(0xff1b),
                    utf8: None,
                    pressed: true,
                    modifiers: Default::default(),
                },
                close_ms,
            );
            app.tick(close_ms);
            let t2 = settle_overflow_caret(&mut app, close_ms, &label);
            assert!(!app.row.is_revealed(), "{label}: reveal stuck after escape");
            assert!(
                app.row.cursor_inside().is_empty(),
                "{label}: stale row cursor keeper {:?}",
                app.row.cursor_inside()
            );
            assert!(
                !app.clock.cursor_in_overflow,
                "{label}: stale overflow hover"
            );
            assert!(
                app.clock_timeline.reappear_pending(),
                "{label}: clock reappear did not rearm after hidden applet close"
            );
            let later = advance_overflow_clock_reappear(&mut app, t2);
            assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
            assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
        }
    }
}

#[test]
fn overflow_caret_display_touch_motion_does_not_park_clock_hover() {
    for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
        let label = format!("touch-motion {mode:?}");
        let mut app = overflow_dock_app("overflow-caret-touch-motion", "top-middle", mode);
        pointer_enter(&mut app, "overflow", 1_100);
        app.tick(1_400);
        pointer_leave(&mut app, 1_500);
        let t = settle_overflow_caret(&mut app, 1_500, &label);
        assert_eq!(app.clock.fade, 0.0, "{label}: temporary caret");

        let (x, y) = point_for(&app, "overflow");
        let touch_ms = t + 200;
        send_touch(&mut app, TouchPhase::Down, x, y, touch_ms);
        send_touch(&mut app, TouchPhase::Motion, x + 2.0, y, touch_ms + 5);
        send_touch(&mut app, TouchPhase::Up, x + 2.0, y, touch_ms + 10);
        assert!(app.row.is_overflow_panel_open(), "{label}: touch reopen");
        assert!(
            !app.clock.cursor_in_overflow,
            "{label}: touch motion parked overflow clock hover"
        );
        assert!(
            !app.row.cursor_inside().contains("overflow"),
            "{label}: touch motion parked row cursor keeper"
        );
        let t = settle_overflow_caret(&mut app, touch_ms + 10, &label);
        assert!(!app.row.is_overflow_panel_open(), "{label}: auto closed");
        assert!(!app.row.is_revealed(), "{label}: collapsed");
        assert!(
            app.clock_timeline.reappear_pending(),
            "{label}: clock reappear did not rearm after touch motion"
        );
        let later = advance_overflow_clock_reappear(&mut app, t);
        assert_eq!(app.clock.fade, 1.0, "{label}: clock at {later}");
        assert_eq!(overflow_clock_fade(&app), 1.0, "{label}: clock face");
        assert!(app.clock_deadline_ms.is_some(), "{label}: clock tick");
    }
}

#[test]
fn touch_hold_keeps_overflow_and_panels_open_past_auto_close_timeout() {
    let touch_close_ms = app("touch-hold-overflow")
        .typed_config
        .timing
        .touch_close_ms as u64;
    let mut app = overflow_dock_app("touch-hold-overflow", "top-middle", OverflowMode::Auto);
    let (x, y) = point_for(&app, "overflow");
    send_touch(&mut app, TouchPhase::Down, x, y, 1_100);
    assert!(app.panel_auto_close.touch_held());
    assert_eq!(app.panel_auto_close.deadline_ms(), None);
    let hold_ms = 1_100 + touch_close_ms + 1_000;
    app.tick(hold_ms);
    assert!(app.row.is_overflow_panel_open(), "held overflow closed");
    assert!(
        app.live.panel_open("overflow"),
        "held overflow panel closed"
    );
    assert!(!app.live.panel.closing);
    let release_ms = hold_ms + 100;
    send_touch(&mut app, TouchPhase::Up, x, y, release_ms);
    assert!(!app.panel_auto_close.touch_held());
    assert_eq!(
        app.panel_auto_close.deadline_ms(),
        Some((release_ms + touch_close_ms) as f64)
    );
    let deadline = release_ms + touch_close_ms;
    app.tick(deadline - 1);
    assert!(
        app.row.is_overflow_panel_open(),
        "released overflow closed early"
    );
    let mut now = deadline;
    for _ in 0..200 {
        if !app.row.is_overflow_panel_open() && !app.row.is_revealed() {
            break;
        }
        let next = app.next_deadline_ms().expect("overflow close deadline");
        now = next.max(now + 1);
        app.tick(now);
    }
    assert!(
        !app.row.is_overflow_panel_open(),
        "released overflow stayed open"
    );
    assert!(!app.row.is_revealed(), "released overflow stayed revealed");

    let mut app = volume_app("touch-hold-volume");
    app.set_screen_size(1440.0, 900.0);
    app.commit_position("top-middle");
    app.sync_model_visibility();
    app.tick(1_000);
    let (vx, vy) = point_for(&app, "volume");
    send_touch(&mut app, TouchPhase::Down, vx, vy, 1_100);
    send_touch(&mut app, TouchPhase::Up, vx, vy, 1_100);
    assert_eq!(app.panel_hub.current(), Some("volume"));
    send_touch(&mut app, TouchPhase::Down, vx, vy, 1_200);
    assert!(
        app.models.pointer_drag.is_some(),
        "panel hold drag was not captured"
    );
    assert!(app.panel_auto_close.touch_held());
    let hold_ms = 1_200 + touch_close_ms + 1_000;
    app.tick(hold_ms);
    assert_eq!(app.panel_hub.current(), Some("volume"), "held panel closed");
    assert!(app.live.panel_open("volume"), "held panel animation closed");
    assert!(!app.live.panel.closing);
    let release_ms = hold_ms + 100;
    send_touch(&mut app, TouchPhase::Up, vx, vy, release_ms);
    assert!(app.models.pointer_drag.is_none());
    assert!(!app.panel_auto_close.touch_held());
    assert_eq!(
        app.panel_auto_close.deadline_ms(),
        Some((release_ms + touch_close_ms) as f64)
    );
    let deadline = release_ms + touch_close_ms;
    app.tick(deadline - 1);
    assert_eq!(
        app.panel_hub.current(),
        Some("volume"),
        "released panel closed early"
    );
    let mut now = deadline;
    for _ in 0..200 {
        if !app.panel_hub.is_open() && !app.live.panel_open("volume") {
            break;
        }
        let next = app.next_deadline_ms().expect("panel close deadline");
        now = next.max(now + 1);
        app.tick(now);
    }
    assert!(!app.panel_hub.is_open(), "released panel stayed open");
}

#[test]
fn touch_open_overflow_auto_closes_across_positions_and_overflow_modes() {
    for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
        for position in crate::layout::POSITIONS {
            let label = format!("{position} {mode:?}");
            let mut app = overflow_dock_app("overflow-touch-close", position, mode);
            let resting = app.layer_specs()[0].clone();
            let (x, y) = point_for(&app, "overflow");
            send_touch(&mut app, TouchPhase::Down, x, y, 1_100);
            send_touch(&mut app, TouchPhase::Up, x, y, 1_110);
            assert!(
                app.row.is_overflow_panel_open(),
                "{label}: touch did not open overflow"
            );
            assert_eq!(
                app.panel_auto_close.timer_delay_ms(),
                Some(app.typed_config.timing.touch_close_ms),
                "{label}: touch timer not armed"
            );
            assert_eq!(app.panel_auto_close.deadline_ms(), Some(6_110.0));
            settle_overflow_dock(&mut app, 1_110, &label);
            assert!(
                !app.row.is_overflow_panel_open(),
                "{label}: overflow panel stayed open"
            );
            assert!(
                !app.live.panel_open("overflow"),
                "{label}: overflow live panel stayed open"
            );
            assert!(
                !app.row.is_revealed() && !app.row.is_revealing(),
                "{label}: overflow band stayed revealed"
            );
            assert_eq!(app.panel_auto_close.deadline_ms(), None);
            assert_eq!(app.panel_auto_close.timer_delay_ms(), None);
            assert_eq!(
                app.layer_specs()[0].wire_size(),
                resting.wire_size(),
                "{label}: band extent did not settle"
            );
            assert_eq!(
                app.layer_specs()[0].margins,
                resting.margins,
                "{label}: band margins did not settle"
            );
        }
    }
}

#[test]
fn touch_open_hidden_applet_panel_after_overflow_closes_and_collapses_band() {
    for mode in [OverflowMode::Auto, OverflowMode::Hide] {
        for position in crate::layout::POSITIONS {
            let label = format!("{position} {mode:?}");
            let mut app = overflow_dock_app("hidden-applet-touch-close", position, mode);
            let resting = app.layer_specs()[0].clone();
            let (ox, oy) = point_for(&app, "overflow");
            send_touch(&mut app, TouchPhase::Down, ox, oy, 1_100);
            send_touch(&mut app, TouchPhase::Up, ox, oy, 1_110);
            let reveal_duration = crate::row::overflow_eval_duration_ms(
                app.typed_config
                    .timing
                    .pill_anim
                    .max(app.typed_config.timing.appear_anim),
            );
            let mut t = 1_110;
            for _ in 0..((reveal_duration / 16.0).ceil() as usize + 200) {
                if !app.row.is_revealing() && !app.live.panel.is_animating() {
                    break;
                }
                t = app.next_deadline_ms().expect("reveal deadline").max(t + 1);
                app.tick(t);
            }
            assert!(
                !app.row.is_revealing(),
                "{label}: overflow reveal did not settle"
            );
            let (x, y) = point_for(&app, "volume");
            t += 10;
            send_touch(&mut app, TouchPhase::Down, x, y, t);
            send_touch(&mut app, TouchPhase::Up, x, y, t + 10);
            assert_eq!(
                app.panel_hub.current(),
                Some("volume"),
                "{label}: hidden applet panel did not open"
            );
            assert_eq!(
                app.panel_auto_close.timer_delay_ms(),
                Some(app.typed_config.timing.touch_close_ms),
                "{label}: hidden panel touch timer not armed"
            );
            settle_overflow_dock(&mut app, t + 10, &label);
            assert!(
                !app.panel_hub.is_open(),
                "{label}: hidden applet panel stayed open"
            );
            assert!(
                !app.row.is_overflow_panel_open(),
                "{label}: overflow panel stayed open"
            );
            assert!(
                !app.row.is_revealed() && !app.row.is_revealing(),
                "{label}: overflow band stayed revealed"
            );
            assert_eq!(app.layer_specs()[0].wire_size(), resting.wire_size());
            assert_eq!(app.layer_specs()[0].margins, resting.margins);
        }
    }
}

#[test]
fn pointer_open_overflow_auto_closes_after_leave_in_every_mode_and_position() {
    for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
        for position in crate::layout::POSITIONS {
            let label = format!("{position} {mode:?}");
            let mut app = overflow_dock_app("overflow-pointer-close", position, mode);
            let resting = app.layer_specs()[0].clone();
            pointer_enter(&mut app, "overflow", 1_100);
            app.tick(1_400);
            assert!(
                app.row.is_overflow_panel_open(),
                "{label}: pointer did not open overflow"
            );
            assert_eq!(app.panel_auto_close.deadline_ms(), None);
            pointer_leave(&mut app, 1_500);
            settle_overflow_dock(&mut app, 1_500, &label);
            assert!(
                !app.row.is_overflow_panel_open(),
                "{label}: overflow pointer panel stayed open"
            );
            assert!(!app.live.panel_open("overflow"));
            assert!(!app.row.is_revealed() && !app.row.is_revealing());
            assert_eq!(app.layer_specs()[0].wire_size(), resting.wire_size());
            assert_eq!(app.layer_specs()[0].margins, resting.margins);
        }
    }
}

#[test]
fn volume_and_brightness_panels_click_and_drag_commit_values() {
    let mut app = volume_app("volume-control");
    set_volume(&mut app, 50.0, false, SpeakerKind::Speaker, 0.0);
    app.apply_brightness_screen(50.0, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, "volume", 1000);
    app.tick(1300);
    assert_eq!(app.panel_hub.current(), Some("volume"));
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = control_backend(&calls);

    let (x, y) = continuous_point(&app, "volume", 80.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        1400,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        1410,
    );
    assert_eq!(app.panel_hub.current(), Some("volume"));
    assert!(app.row.entry("volume").unwrap().panel_open);
    let entries = calls.lock().unwrap().clone();
    assert!(
        entries.iter().any(|call| call["domain"] == "volume"
            && call["member"] == "setVolume"
            && call["args"][0] == 80.0),
        "{entries:?}"
    );
    assert_eq!(app.live.applet("volume").unwrap().target, 80.0);

    calls.lock().unwrap().clear();
    let (sx, sy) = continuous_point(&app, "volume", 80.0);
    let (ex, ey) = continuous_point(&app, "volume", 65.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        sx,
        sy,
        1500,
    );
    send_pointer(&mut app, PointerKind::Motion, ex, ey, 1510);
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        ex,
        ey,
        1520,
    );
    assert_eq!(app.panel_hub.current(), Some("volume"));
    let entries = calls.lock().unwrap().clone();
    assert!(
        entries.iter().any(|call| call["domain"] == "volume"
            && call["member"] == "setVolume"
            && call["args"][0] == 65.0),
        "{entries:?}"
    );

    pointer_leave(&mut app, 1600);
    app.tick(2200);
    app.tick(2600);
    pointer_enter(&mut app, "brightness", 3000);
    app.tick(3300);
    assert_eq!(app.panel_hub.current(), Some("brightness"));
    calls.lock().unwrap().clear();
    let (x, y) = continuous_point(&app, "brightness", 72.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        3400,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        3410,
    );
    assert_eq!(app.panel_hub.current(), Some("brightness"));
    let entries = calls.lock().unwrap().clone();
    assert!(
        entries.iter().any(|call| call["domain"] == "brightness"
            && call["member"] == "setScreenBrightness"
            && call["args"][0] == 72.0),
        "{entries:?}"
    );
}

fn open_control_panel(
    name: &str,
    value: f64,
) -> (
    DockApp,
    std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
) {
    let mut app = volume_app(&format!("control-{name}"));
    set_volume(&mut app, 50.0, false, SpeakerKind::Speaker, 0.0);
    app.apply_brightness_screen(50.0, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, name, 1000);
    app.tick(1300);
    assert_eq!(app.panel_hub.current(), Some(name));
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = control_backend(&calls);
    let (x, y) = continuous_point(&app, name, value);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x,
        y,
        1400,
    );
    (app, calls)
}

#[test]
fn volume_and_brightness_drags_render_fractional_sliders_with_step_readouts() {
    for name in ["volume", "brightness"] {
        let (mut app, calls) = open_control_panel(name, 50.0);
        let mut frames = Vec::new();
        for (index, value) in [55.1, 55.4, 55.7].into_iter().enumerate() {
            let (x, y) = continuous_point(&app, name, value);
            send_pointer(&mut app, PointerKind::Motion, x, y, 1440 + index as u64);
            let applet = app.live.applet(name).unwrap();
            assert!(applet.dragging, "{name} drag flag");
            assert!(
                (applet.display - value).abs() < 0.02,
                "{name} display {} != {value}",
                applet.display
            );
            assert_eq!(applet.target, value.round());
            let sample = app.samples.get(name).unwrap().live.clone().unwrap();
            assert!(sample.dragging);
            assert!((sample.value - value).abs() < 0.02);
            let readout = if name == "volume" {
                tinshell_applets::applets::volume::format_volume_readout(sample.value)
            } else {
                tinshell_applets::applets::brightness::format_brightness_readout(sample.value)
            };
            assert_eq!(readout, format!("{}", value.round() as i64));
            let (width, height) = app.layer_specs()[0].wire_size();
            let mut surface = app.render_window("pill", width, height, 1.0).unwrap();
            frames.push(surface.data().unwrap().to_vec());
        }
        assert_ne!(
            frames[0], frames[1],
            "{name} fill/icon geometry must move fractionally within one step"
        );
        let (mx, my) = continuous_point(&app, name, 55.4);
        send_pointer(&mut app, PointerKind::Motion, mx, my, 1450);
        match name {
            "volume" => app.apply_volume_state(
                &VolumeState {
                    available: true,
                    volume: 55.0,
                    muted: false,
                    kind: SpeakerKind::Speaker,
                },
                1451.0,
            ),
            _ => app.apply_brightness_screen(55.0, 1451.0),
        }
        app.tick(1451);
        let applet = app.live.applet(name).unwrap();
        assert!(
            (applet.display - 55.4).abs() < 0.02,
            "{name} reading echo moved the drag display to {}",
            applet.display
        );
        let (fx, fy) = continuous_point(&app, name, 55.7);
        send_pointer(&mut app, PointerKind::Motion, fx, fy, 1455);
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            fx,
            fy,
            1460,
        );
        let entries = calls.lock().unwrap().clone();
        let last_call = entries.last().expect("release commit");
        assert_eq!(last_call["args"][0], serde_json::json!(56.0));
        for call in &entries {
            assert_eq!(call["args"][0].as_f64().unwrap().fract(), 0.0);
        }
        assert!(!app.live.applet(name).unwrap().dragging);
    }
}

#[test]
fn rapid_volume_drag_updates_display_and_commits_only_final_value() {
    let (mut app, calls) = open_control_panel("volume", 50.0);
    let mut previous = app.live.applet("volume").unwrap().display;
    let mut last = (0.0, 0.0);
    for step in 0..200u64 {
        let value = 20.0 + step as f64 * 0.2;
        let (x, y) = continuous_point(&app, "volume", value);
        send_pointer(&mut app, PointerKind::Motion, x, y, 1410 + step);
        let applet = app.live.applet("volume").unwrap();
        assert_ne!(applet.display, previous, "display stalled at step {step}");
        assert!(
            (applet.display - value).abs() < 0.01,
            "display {} != {value} at step {step}",
            applet.display
        );
        assert_eq!(applet.target, value.round());
        previous = applet.display;
        last = (x, y);
    }
    assert!(
        calls.lock().unwrap().is_empty(),
        "motion committed synchronously: {:?}",
        calls.lock().unwrap()
    );
    assert_eq!(app.live_commits.pending_len(), 1);
    assert_eq!(app.live_commits.awaiting_len(), 1);
    let target = app.live.applet("volume").unwrap().target;
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        last.0,
        last.1,
        2000,
    );
    let entries = calls.lock().unwrap().clone();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["domain"], "volume");
    assert_eq!(entries[0]["member"], "setVolume");
    assert_eq!(entries[0]["args"][0], serde_json::json!(target));
    assert_eq!(app.live_commits.pending_len(), 0);
    assert_eq!(app.live_commits.awaiting_len(), 1);
}

#[test]
fn battery_and_workspaces_drags_move_display_continuously_between_steps() {
    for (name, step, start, end, expected) in [
        ("battery", 5.0, 80.0, 63.2, 65.0),
        ("workspaces", 10.0, 10.0, 33.2, 30.0),
    ] {
        let mut app = volume_app(&format!("slider-{name}"));
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = slider_backend(&calls, 80.0, 2);
        app.models.tablet = true;
        app.models.tablet_seeded = true;
        app.apply_overflow_mode(OverflowMode::Show);
        app.sync_model_visibility();
        app.refresh_all_models(1_000);
        app.schedule_all_polls(0);
        app.tick(1_000);
        app.open_panel_from_route(name, PanelOrigin::Pointer, 1_100.0, false);
        app.tick(1_300);
        assert!(app.row.entry(name).unwrap().panel_open);
        let (sx, sy) = continuous_point(&app, name, start);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            sx,
            sy,
            1_400,
        );
        let first = if end < start {
            start - 5.0
        } else {
            start + 5.0
        };
        let (bx, by) = continuous_point(&app, name, first);
        send_pointer(&mut app, PointerKind::Motion, bx, by, 1_401);
        let (mut display, _) = rendered_slider_value(&app, name);
        for step_index in 0..12u64 {
            let value = first + (end - first) * (step_index as f64 + 1.0) / 12.0;
            let (x, y) = continuous_point(&app, name, value);
            send_pointer(&mut app, PointerKind::Motion, x, y, 1_402 + step_index * 80);
            app.tick(1_407 + step_index * 80);
            let (sample, target) = rendered_slider_value(&app, name);
            if step_index > 0 {
                assert!(
                    (sample - display).abs() > 0.05,
                    "{name} display stalled at {sample} after {display}"
                );
            }
            assert!(
                (sample - value).abs() < 0.1,
                "{name} display {sample} != {value}"
            );
            assert_eq!(target % step, 0.0);
            display = sample;
        }
        assert!(
            (display - end).abs() < 0.1,
            "{name} display drifted to {display} instead of {end}"
        );
        let (last_x, last_y) = continuous_point(&app, name, end);
        send_pointer(&mut app, PointerKind::Motion, last_x, last_y, 2_400);
        let target = send_release(&mut app, last_x, last_y, 2_410, name);
        assert_eq!(target, expected);
        let entries = calls.lock().unwrap().clone();
        match name {
            "battery" => {
                assert!(entries.iter().any(|call| call["domain"] == "fs"
                    && call["member"] == "writeFileAsync"
                    && call["args"][1] == "65"));
                assert!(entries.iter().any(|call| call["domain"] == "battery"
                    && call["member"] == "chargeThresholdStore.set"
                    && call["args"][1] == 65));
            }
            "workspaces" => {
                assert!(entries.iter().any(|call| call["domain"] == "workspaces"
                    && call["member"] == "jumpToWorkspace"
                    && call["args"][0] == 4));
            }
            _ => {}
        }
    }
}

struct SliderFake {
    name: &'static str,
    cap: f64,
    active: i64,
    calls: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl tinshell_applets::domains::Domain for SliderFake {
    fn name(&self) -> &'static str {
        self.name
    }

    fn members(&self) -> &'static [&'static str] {
        match self.name {
            "battery" => &[
                "batteryState",
                "chargeThresholdStore.get",
                "chargeThresholdStore.set",
            ],
            "workspaces" => &["fetchWorkspaceState", "jumpToWorkspace"],
            _ => &["readFileAsync", "writeFileAsync"],
        }
    }

    fn call(
        &mut self,
        member: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
        let arg = args.first().cloned().unwrap_or(serde_json::Value::Null);
        if member == "writeFileAsync"
            || member == "chargeThresholdStore.set"
            || member == "jumpToWorkspace"
        {
            self.calls.lock().unwrap().push(serde_json::json!({
                "domain": self.name,
                "member": member,
                "args": args,
            }));
        }
        if ((self.name == "battery" && member == "chargeThresholdStore.set")
            || (self.name == "fs" && member == "writeFileAsync"))
            && let Some(next) = args.get(1).and_then(|value| {
                value
                    .as_f64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            })
        {
            self.cap = next;
        }
        match (self.name, member) {
            ("battery", "batteryState") => Ok(serde_json::json!({
                "percentage": 80,
                "wattage": null,
                "status": "Discharging"
            })),
            ("battery", "chargeThresholdStore.get") => Ok(serde_json::json!(self.cap)),
            ("battery", "chargeThresholdStore.set") => Ok(serde_json::json!(true)),
            ("workspaces", "fetchWorkspaceState") => {
                Ok(serde_json::json!({"event": [{"active": self.active}]}))
            }
            ("workspaces", "jumpToWorkspace") => Ok(serde_json::Value::Null),
            ("fs", "readFileAsync") => Ok(serde_json::json!(format!("{}", self.cap))),
            ("fs", "writeFileAsync") => Ok(serde_json::json!(true)),
            _ => {
                let _ = arg;
                Ok(serde_json::Value::Null)
            }
        }
    }
}

fn slider_backend(
    calls: &std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    cap: f64,
    active: i64,
) -> tinshell_applets::Backend {
    let mut backend = tinshell_applets::Backend::empty();
    for name in ["battery", "workspaces", "fs"] {
        backend.register_domain(Box::new(SliderFake {
            name,
            cap,
            active,
            calls: calls.clone(),
        }));
    }
    backend
}

fn rendered_slider_value(app: &DockApp, name: &str) -> (f64, f64) {
    match name {
        "battery" => {
            let Some(crate::render::LiveVisual::Battery(sample)) = app
                .samples
                .get(name)
                .and_then(|sample| sample.visual.as_ref())
            else {
                panic!("missing battery sample");
            };
            (sample.value, app.models.battery.slider.target)
        }
        "workspaces" => {
            let Some(crate::render::LiveVisual::Workspaces(sample)) = app
                .samples
                .get(name)
                .and_then(|sample| sample.visual.as_ref())
            else {
                panic!("missing workspaces sample");
            };
            (sample.value, app.models.workspaces.slider.target)
        }
        _ => panic!("unexpected slider {name}"),
    }
}

fn send_release(app: &mut DockApp, x: f64, y: f64, now_ms: u64, name: &str) -> f64 {
    send_pointer(
        app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x,
        y,
        now_ms,
    );
    if name == "battery" {
        app.models.battery.slider.target
    } else {
        app.models.workspaces.slider.target
    }
}

#[test]
fn long_high_frequency_drag_keeps_work_bounded_and_release_exact() {
    let (mut app, calls) = open_control_panel("volume", 50.0);
    let mut last = (0.0, 0.0);
    for step in 0..500u64 {
        let phase = step % 120;
        let value = if phase < 60 {
            20.0 + phase as f64
        } else {
            80.0 - (phase - 60) as f64
        };
        let (x, y) = continuous_point(&app, "volume", value);
        send_pointer(&mut app, PointerKind::Motion, x, y, 1401 + step);
        app.tick(1401 + step);
        assert!(app.live_commits.pending_len() <= 1);
        assert!(app.live_commits.awaiting_len() <= 1);
        last = (x, y);
    }
    let during = calls.lock().unwrap().len();
    assert!(during > 0, "drag did not commit live updates");
    assert!(during <= 20, "drag sent {during} writes for 500 motions");
    let target = app.live.applet("volume").unwrap().target;
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        last.0,
        last.1,
        1902,
    );
    let entries = calls.lock().unwrap().clone();
    assert!(entries.len() <= 21, "{entries:?}");
    let final_call = entries.last().expect("final commit");
    assert_eq!(final_call["member"], "setVolume");
    assert_eq!(final_call["args"][0], serde_json::json!(target));
    assert_eq!(app.live_commits.pending_len(), 0);
    assert_eq!(app.live_commits.awaiting_len(), 1);
}

#[test]
fn stale_readings_do_not_overwrite_newer_volume_or_brightness_targets() {
    let (mut app, calls) = open_control_panel("volume", 50.0);
    let (mx, my) = continuous_point(&app, "volume", 80.0);
    send_pointer(&mut app, PointerKind::Motion, mx, my, 1510);
    assert_eq!(app.live.applet("volume").unwrap().target, 80.0);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 50.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        1511.0,
    );
    assert_eq!(app.live.applet("volume").unwrap().target, 80.0);
    app.tick(1510);
    app.tick(1543);
    let entries = calls.lock().unwrap().clone();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["args"][0], 80.0);
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        mx,
        my,
        1600,
    );
    assert_eq!(calls.lock().unwrap().len(), 1);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 80.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        1601.0,
    );
    assert_eq!(app.live_commits.awaiting_len(), 0);

    let (mut app, calls) = open_control_panel("brightness", 50.0);
    let (mx, my) = continuous_point(&app, "brightness", 75.0);
    send_pointer(&mut app, PointerKind::Motion, mx, my, 1510);
    app.apply_brightness_screen(50.0, 1511.0);
    assert_eq!(app.live.applet("brightness").unwrap().target, 75.0);
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        mx,
        my,
        1600,
    );
    let entries = calls.lock().unwrap().clone();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["domain"], "brightness");
    assert_eq!(entries[0]["member"], "setScreenBrightness");
    assert_eq!(entries[0]["args"][0], 75.0);
    assert_eq!(app.live_commits.pending_len(), 0);
}

#[test]
fn touch_cancel_restores_volume_display_without_committing() {
    let mut app = volume_app("volume-cancel");
    set_volume(&mut app, 50.0, true, SpeakerKind::Speaker, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, "volume", 1000);
    app.tick(1300);
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = control_backend(&calls);
    let (sx, sy) = continuous_point(&app, "volume", 50.0);
    send_touch(&mut app, TouchPhase::Down, sx, sy, 1400);
    assert!(app.models.pointer_drag.is_some());
    let (mx, my) = continuous_point(&app, "volume", 80.0);
    send_touch(&mut app, TouchPhase::Motion, mx, my, 1410);
    assert_eq!(app.live.applet("volume").unwrap().target, 80.0);
    assert!(!app.live.applet("volume").unwrap().muted);
    assert_eq!(app.live_commits.pending_len(), 1);
    assert!(calls.lock().unwrap().is_empty());
    send_touch(&mut app, TouchPhase::Cancel, mx, my, 1420);
    assert!(app.models.pointer_drag.is_none());
    let applet = app.live.applet("volume").unwrap();
    assert_eq!(applet.display, 50.0);
    assert_eq!(applet.target, 50.0);
    assert_eq!(applet.reading, 50.0);
    assert!(applet.muted);
    assert_eq!(app.live_commits.pending_len(), 0);
    assert_eq!(app.live_commits.awaiting_len(), 0);
    app.tick(1600);
    app.tick(2000);
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn hovering_from_one_applet_to_another_animates_the_previous_panel_closed() {
    let mut app = volume_app("hover-switch");
    set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
    app.apply_brightness_screen(80.0, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, "volume", 1000);
    app.tick(1150);
    app.tick(1300);
    assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
    assert_eq!(app.live.panel.growth, 1.0);

    pointer_enter(&mut app, "brightness", 2000);
    assert_eq!(app.panel_hub.current(), Some("brightness"));
    assert_eq!(app.live.panel.name.as_deref(), Some("brightness"));
    assert_eq!(app.live.panel.growth, 0.0);
    assert!(app.live.closing_panels.contains_key("volume"));
    assert_eq!(app.live.closing_panels["volume"].growth, 1.0);
    assert!(app.row.entry("volume").unwrap().panel_open);
    assert!(app.row.entry("brightness").unwrap().panel_open);
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 140.0);
    let volume = app.samples.get("volume").unwrap().live.clone().unwrap();
    assert_eq!(volume.growth, 1.0);
    assert!(
        app.next_deadline_ms()
            .is_some_and(|deadline| deadline <= 2017)
    );

    app.tick(2150);
    let volume = app.samples.get("volume").unwrap().live.clone().unwrap();
    let brightness = app.samples.get("brightness").unwrap().live.clone().unwrap();
    assert!((volume.growth - 0.875).abs() < 0.001, "{}", volume.growth);
    assert!(
        (brightness.growth - 0.5).abs() < 0.001,
        "{}",
        brightness.growth
    );
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 127.0);
    assert_eq!(app.row.entry("brightness").unwrap().panel_oh, 87.0);
    assert!(app.row.entry("volume").unwrap().panel_open);

    app.tick(2299);
    assert!(app.live.closing_panels.contains_key("volume"));
    app.tick(2300);
    assert!(!app.live.closing_panels.contains_key("volume"));
    assert!(!app.row.entry("volume").unwrap().panel_open);
    assert_eq!(app.row.entry("volume").unwrap().panel_oh, 34.0);
    assert_eq!(app.live.panel.name.as_deref(), Some("brightness"));
    assert_eq!(app.live.panel.growth, 1.0);
    assert_eq!(app.panel_hub.current(), Some("brightness"));
}

#[test]
fn reentering_a_retiring_panel_reopens_it_and_retires_the_other() {
    let mut app = volume_app("hover-reentry");
    set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
    app.apply_brightness_screen(80.0, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, "volume", 1000);
    app.tick(1300);
    pointer_enter(&mut app, "brightness", 2000);
    app.tick(2150);
    assert!(app.live.closing_panels.contains_key("volume"));
    pointer_enter(&mut app, "volume", 2150);
    assert_eq!(app.panel_hub.current(), Some("volume"));
    assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
    assert!(!app.live.panel.closing);
    assert!((app.live.panel.growth - 0.875).abs() < 0.001);
    assert!(app.live.closing_panels.contains_key("brightness"));
    assert!(app.row.entry("brightness").unwrap().panel_open);
    app.tick(2200);
    assert_eq!(app.live.panel.growth, 1.0);
    app.tick(2450);
    assert!(!app.live.closing_panels.contains_key("brightness"));
    assert!(!app.row.entry("brightness").unwrap().panel_open);
    assert_eq!(app.live.panel.name.as_deref(), Some("volume"));
}

#[test]
fn opening_animation_steps_intermediate_frames_for_the_full_span() {
    let mut app = volume_app("open-frames");
    set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, "volume", 1000);
    let mut now = 1000u64;
    let mut frames = 0usize;
    let mut intermediate = 0usize;
    while now < 1400 {
        let deadline = app.next_deadline_ms().expect("frame deadline");
        assert!(
            deadline <= now + 18,
            "frame gap at {now}: deadline {deadline}"
        );
        now = deadline;
        app.tick(now);
        frames += 1;
        let growth = app.live.panel.growth;
        if growth > 0.0 && growth < 1.0 {
            intermediate += 1;
        }
        if growth >= 1.0 {
            break;
        }
    }
    assert_eq!(app.live.panel.growth, 1.0);
    assert!(
        intermediate >= 10,
        "only {intermediate} intermediate frames"
    );
    assert!((1299..=1301).contains(&now), "completed at {now}");
    assert!(frames >= 16, "only {frames} frames");
}

#[test]
fn panel_open_close_reopen_and_action_close_match_v1_frame_timelines() {
    let mut app = volume_app("panel-timeline");
    set_volume(&mut app, 100.0, false, SpeakerKind::Speaker, 0.0);
    app.tick(1000);
    pointer_enter(&mut app, "volume", 1000);
    let mut now = 1000u64;
    let mut open_frames = 0usize;
    while app.live.panel.is_animating() {
        now = app.next_deadline_ms().expect("open frame deadline");
        assert!(now <= 1300);
        app.tick(now);
        open_frames += 1;
        let expected = ((now - 1000) as f64 / 300.0).clamp(0.0, 1.0);
        assert!(
            (app.live.panel.growth - expected).abs() < 1e-9,
            "open frame t={now}: growth {} expected {expected}",
            app.live.panel.growth
        );
        if open_frames == 1 {
            assert!(
                app.live.panel.growth > 0.05 && app.live.panel.growth < 0.06,
                "v1 opening grows linearly from the start: {}",
                app.live.panel.growth
            );
        }
    }
    assert_eq!(now, 1300);
    assert!(open_frames >= 17, "open frames {open_frames}");

    pointer_leave(&mut app, 2000);
    assert_eq!(app.live.panel.leave_deadline_ms, Some(2220.0));
    app.tick(2219);
    assert!(!app.live.panel.closing);
    app.tick(2220);
    assert!(app.live.panel.closing);
    let mut close_frames = 0usize;
    let mut now = 2220u64;
    while app.panel_hub.is_open() {
        now = app.next_deadline_ms().expect("close frame deadline");
        assert!(now <= 2520, "close overran at {now}");
        app.tick(now);
        close_frames += 1;
        let t = ((now - 2220) as f64 / 300.0).clamp(0.0, 1.0);
        let expected = 1.0 - t * t * t;
        if app.panel_hub.is_open() {
            assert!(
                (app.live.panel.growth - expected).abs() < 1e-9,
                "close frame t={now}: growth {} expected {expected}",
                app.live.panel.growth
            );
        }
        if close_frames == 1 {
            assert!(
                app.live.panel.growth > 0.999,
                "v1 close starts slowly (cubic ease-in), not as reversed linear open: {}",
                app.live.panel.growth
            );
        }
    }
    assert_eq!(now, 2520);
    assert!(close_frames >= 17, "close frames {close_frames}");

    pointer_enter(&mut app, "volume", 3000);
    app.tick(3300);
    pointer_leave(&mut app, 4000);
    app.tick(4220);
    app.tick(4370);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    pointer_enter(&mut app, "volume", 4370);
    assert!(!app.live.panel.closing);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    let reopen_start = 4370.0_f64;
    let reopen_dur = 300.0 * (1.0 - 0.875);
    app.tick(4387);
    let expected = 0.875 + ((4387.0 - reopen_start) / reopen_dur) * 0.125;
    assert!(
        (app.live.panel.growth - expected).abs() < 1e-6,
        "reopen growth {} expected {expected}",
        app.live.panel.growth
    );
    app.tick(4408);
    assert_eq!(app.live.panel.growth, 1.0);

    for (key, step) in [
        ("wifi", 1usize),
        ("bluetooth", 1),
        ("screengrab", 2),
        ("performance", 1),
        ("media", 0),
    ] {
        let mut action_app = volume_app(&format!("action-stay-{key}"));
        action_app.sync_model_visibility();
        action_app.tick(1000);
        pointer_enter(&mut action_app, key, 1000);
        action_app.tick(1300);
        assert_eq!(action_app.panel_hub.current(), Some(key));
        action_app.run_step_action(key, step, 1300);
        assert!(!action_app.live.panel.closing, "{key} step {step}");
        assert!(
            action_app.panel_hub.is_open(),
            "{key} step {step} closes after selection"
        );
        action_app.tick(1450);
        assert!(
            action_app.panel_hub.is_open(),
            "{key} step {step} did not stay open"
        );
        assert_eq!(action_app.live.panel.growth, 1.0);
    }

    let mut lock_app = volume_app("action-close-lockSession");
    lock_app.sync_model_visibility();
    lock_app.tick(1000);
    pointer_enter(&mut lock_app, "lockSession", 1000);
    lock_app.tick(1300);
    assert_eq!(lock_app.panel_hub.current(), Some("lockSession"));
    lock_app.run_step_action("lockSession", 2, 1300);
    assert!(lock_app.live.panel.closing);
    lock_app.tick(1450);
    assert!((lock_app.live.panel.growth - 0.875).abs() < 1e-9);
    lock_app.tick(1600);
    assert!(!lock_app.panel_hub.is_open());

    let mut key_app = volume_app("escape-close");
    set_volume(&mut key_app, 100.0, false, SpeakerKind::Speaker, 0.0);
    key_app.tick(1000);
    pointer_enter(&mut key_app, "volume", 1000);
    key_app.tick(1300);
    key_app.handle_window_event(
        &WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff1b),
            utf8: None,
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
        1400,
    );
    assert!(key_app.live.panel.closing);
    key_app.tick(1550);
    assert!((key_app.live.panel.growth - 0.875).abs() < 1e-9);
    key_app.tick(1700);
    assert!(!key_app.panel_hub.is_open());
}

#[test]
fn wifi_and_bluetooth_panels_pin_with_their_menu_and_close_animated() {
    for (key, menu_kind) in [
        ("wifi", crate::app::MenuKind::Wifi),
        ("bluetooth", crate::app::MenuKind::Bluetooth),
    ] {
        let mut app = volume_app(&format!("pin-{key}"));
        app.sync_model_visibility();
        app.tick(1000);
        pointer_enter(&mut app, key, 1000);
        app.tick(1300);
        assert_eq!(app.panel_hub.current(), Some(key));
        app.run_step_action(key, 3, 1300);
        assert_eq!(app.menus.open, Some(menu_kind));
        assert!(!app.live.panel.closing);
        assert!(app.panel_hub.is_open());
        for step in [0usize, 1, 2] {
            app.run_step_action(key, step, 1350);
            assert_eq!(
                app.menus.open,
                Some(menu_kind),
                "{key} step {step} closes the pinned menu"
            );
            assert!(
                app.panel_hub.is_open() && !app.live.panel.closing,
                "{key} step {step} closes the pinned panel"
            );
        }
        let (x, y) = point_for(&app, key);
        send_pointer(&mut app, PointerKind::Motion, x, y, 1500);
        pointer_leave(&mut app, 1600);
        app.tick(1900);
        assert!(app.panel_hub.is_open());
        assert!(!app.live.panel.closing);
        app.run_step_action(key, 3, 2000);
        assert_eq!(app.menus.open, None);
        assert!(app.live.panel.closing);
        app.tick(2150);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        app.tick(2300);
        assert!(!app.panel_hub.is_open());

        pointer_enter(&mut app, key, 2400);
        app.tick(2700);
        app.run_step_action(key, 3, 2700);
        assert_eq!(app.menus.open, Some(menu_kind));
        app.close_menu(2800);
        assert!(app.live.panel.closing);
        app.tick(2950);
        assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
        app.tick(3100);
        assert!(!app.panel_hub.is_open());
    }
}

#[test]
fn screengrab_panel_pins_with_its_menu_and_closes_animated() {
    let mut app = volume_app("pin-screengrab");
    app.models.screengrab.hidden = false;
    app.sync_model_visibility();
    app.tick(1000);
    pointer_enter(&mut app, "screengrab", 1000);
    app.tick(1300);
    assert_eq!(app.panel_hub.current(), Some("screengrab"));
    app.run_step_action("screengrab", 0, 1300);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(!app.menus.capture_video);
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    app.run_step_action("screengrab", 2, 1350);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    app.run_step_action("screengrab", 1, 1400);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(app.menus.capture_video);
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    let (x, y) = point_for(&app, "screengrab");
    send_pointer(&mut app, PointerKind::Motion, x, y, 1450);
    pointer_leave(&mut app, 1500);
    app.tick(1800);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(app.panel_hub.is_open());
    assert!(!app.live.panel.closing);
    app.run_step_action("screengrab", 1, 1900);
    assert_eq!(app.menus.open, None);
    assert!(app.live.panel.closing);
    app.tick(2050);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    app.tick(2200);
    assert!(!app.panel_hub.is_open());

    pointer_enter(&mut app, "screengrab", 2300);
    app.tick(2600);
    app.run_step_action("screengrab", 3, 2600);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    pointer_leave(&mut app, 2700);
    app.tick(3000);
    assert!(app.panel_hub.is_open());
    app.close_menu(3100);
    assert!(app.live.panel.closing);
    app.tick(3250);
    assert!((app.live.panel.growth - 0.875).abs() < 1e-9);
    app.tick(3400);
    assert!(!app.panel_hub.is_open());
}

#[test]
fn menu_option_click_keeps_panel_pinned_through_visit_when_pointer_leaves() {
    for (key, menu_kind, step) in [
        ("wifi", MenuKind::Wifi, 3usize),
        ("bluetooth", MenuKind::Bluetooth, 3),
        ("screengrab", MenuKind::ScreengrabCapture, 0),
    ] {
        let mut app = volume_app(&format!("menu-option-pin-{key}"));
        app.typed_config.timing.leave_grace = 50.0;
        if key == "screengrab" {
            app.models.screengrab.hidden = false;
        }
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, key, 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some(key));

        let (x, y) = step_point(&app, key, step as f64);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x,
            y,
            1_410,
        );
        pointer_leave(&mut app, 1_415);
        // Leave grace expires before the snap commit opens the menu.
        app.tick(1_466);
        assert!(
            app.panel_hub.is_open() && !app.live.panel.closing,
            "{key}: pointer leave mid-visit closed the panel"
        );
        let (vx, vy) = point_for(&app, "volume");
        send_pointer(&mut app, PointerKind::Motion, vx, vy, 1_480);
        assert_eq!(app.panel_hub.current(), Some(key));

        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let commit = 1_410 + snap.ceil() as u64;
        app.tick(commit);
        assert_eq!(app.menus.open, Some(menu_kind), "{key}: menu opens");
        assert!(
            app.panel_hub.is_open() && !app.live.panel.closing,
            "{key}: panel stays pinned after commit"
        );
        let settled_at = commit + ext.ceil() as u64 + 20;
        app.tick(settled_at);
        assert_eq!(app.menus.open, Some(menu_kind));
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        assert_eq!(app.menus.option_pin, None);
        let settled = app.models.step_live(key).unwrap();
        assert_eq!((settled.display, settled.target), (0.0, 0.0));
        assert!(!settled.is_animating());

        let (vx, vy) = point_for(&app, "volume");
        send_pointer(&mut app, PointerKind::Motion, vx, vy, settled_at + 10);
        assert_eq!(app.panel_hub.current(), Some(key));
        assert_eq!(app.menus.open, Some(menu_kind));

        let close_at = settled_at + 100;
        app.close_menu(close_at);
        assert_eq!(app.menus.open, None);
        assert!(app.live.panel.closing);
        app.tick(close_at + (app.typed_config.timing.pill_anim / 2.0).ceil() as u64);
        assert!(app.live.panel.growth > 0.0 && app.live.panel.growth < 1.0);
        app.tick(close_at + app.typed_config.timing.pill_anim.ceil() as u64 + 20);
        assert!(!app.panel_hub.is_open());
    }
}

#[test]
fn screengrab_capture_mode_switch_pins_through_visit_when_pointer_leaves() {
    let mut app = volume_app("capture-mode-pin-leave");
    app.typed_config.timing.leave_grace = 50.0;
    app.models.screengrab.hidden = false;
    app.sync_model_visibility();
    app.tick(1_000);
    pointer_enter(&mut app, "screengrab", 1_000);
    app.tick(1_300);
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;

    let (x0, y0) = step_point(&app, "screengrab", 0.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x0,
        y0,
        1_400,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x0,
        y0,
        1_410,
    );
    let still_commit = 1_410 + snap.ceil() as u64;
    app.tick(still_commit);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(!app.menus.capture_video);
    app.tick(still_commit + ext.ceil() as u64 + 20);

    let (x1, y1) = step_point(&app, "screengrab", 1.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x1,
        y1,
        2_000,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x1,
        y1,
        2_010,
    );
    pointer_leave(&mut app, 2_015);
    app.tick(2_066);
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    let video_commit = 2_010 + snap.ceil() as u64;
    app.tick(video_commit);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(app.menus.capture_video);
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    app.tick(video_commit + ext.ceil() as u64 + 20);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
    assert!(app.panel_hub.is_open() && !app.live.panel.closing);
    let settled = app.models.step_live("screengrab").unwrap();
    assert_eq!((settled.display, settled.target), (0.0, 0.0));

    let reselect_at = video_commit + ext.ceil() as u64 + 100;
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x1,
        y1,
        reselect_at,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x1,
        y1,
        reselect_at + 10,
    );
    let close_commit = reselect_at + 10 + snap.ceil() as u64;
    app.tick(close_commit);
    assert_eq!(app.menus.open, None);
    assert!(app.live.panel.closing);
    app.tick(close_commit + (app.typed_config.timing.pill_anim / 2.0).ceil() as u64);
    assert!(app.live.panel.growth > 0.0 && app.live.panel.growth < 1.0);
    app.tick(close_commit + app.typed_config.timing.pill_anim.ceil() as u64 + 20);
    assert!(!app.panel_hub.is_open());
}

#[test]
fn normal_leave_grace_still_closes_unpinned_menu_applet_panels() {
    for key in ["wifi", "bluetooth", "screengrab"] {
        let mut app = volume_app(&format!("leave-grace-{key}"));
        if key == "screengrab" {
            app.models.screengrab.hidden = false;
        }
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, key, 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some(key));
        assert_eq!(app.menus.open, None);
        pointer_leave(&mut app, 1_400);
        app.tick(1_400 + app.typed_config.timing.leave_grace.ceil() as u64);
        assert!(app.live.panel.closing, "{key}: leave grace starts close");
        app.tick(
            1_400
                + app.typed_config.timing.leave_grace.ceil() as u64
                + app.typed_config.timing.pill_anim.ceil() as u64
                + 20,
        );
        assert!(!app.panel_hub.is_open(), "{key}: panel closes");
    }
}

#[test]
fn screengrab_disc_stays_default_on_action_clicks_and_tracks_recording_and_menu() {
    use std::sync::{Arc, Mutex};
    struct RecordingDomain(Arc<Mutex<bool>>);
    impl tinshell_applets::domains::Domain for RecordingDomain {
        fn name(&self) -> &'static str {
            "screengrab"
        }
        fn members(&self) -> &'static [&'static str] {
            &["isRecording", "startRecording", "stopRecording"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "isRecording" => Ok(serde_json::json!(*self.0.lock().unwrap())),
                "startRecording" => {
                    *self.0.lock().unwrap() = true;
                    Ok(serde_json::Value::Null)
                }
                "stopRecording" => {
                    *self.0.lock().unwrap() = false;
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    let recording = Arc::new(Mutex::new(false));
    let mut app = volume_app("screengrab-disc");
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(RecordingDomain(recording.clone())));
    app.backend = backend;
    app.models.screengrab.hidden = false;
    app.sync_model_visibility();
    app.tick(1_000);
    pointer_enter(&mut app, "screengrab", 1_000);
    app.tick(1_300);
    assert_eq!(app.panel_hub.current(), Some("screengrab"));
    let step_state = |app: &DockApp| {
        let step = app.models.step_live("screengrab").unwrap();
        (step.display, step.target)
    };
    assert_eq!(step_state(&app), (0.0, 0.0));

    let (x2, y2) = step_point(&app, "screengrab", 2.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x2,
        y2,
        1_400,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x2,
        y2,
        1_410,
    );
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    let after_release = app.models.step_live("screengrab").unwrap().display;
    assert_eq!(after_release, 0.0);
    app.tick(1_410 + (snap / 2.0).ceil() as u64);
    let mid_snap = app.models.step_live("screengrab").unwrap().display;
    assert!(
        mid_snap > 0.0 && mid_snap < 2.0,
        "action click visits option 2 mid-snap: {mid_snap}"
    );
    let commit_ms = 1_410 + snap.ceil() as u64;
    app.tick(commit_ms);
    let committed = app.models.step_live("screengrab").unwrap();
    assert_eq!((committed.display, committed.target), (2.0, 0.0));
    assert!(committed.is_animating());
    app.tick(commit_ms + (ext / 2.0).ceil() as u64);
    let mid_return = app.models.step_live("screengrab").unwrap().display;
    assert!(mid_return > 0.0 && mid_return < 2.0);
    app.tick(commit_ms + ext.ceil() as u64);
    assert_eq!(
        step_state(&app),
        (0.0, 0.0),
        "action click settles back on the default slot after visiting"
    );

    *recording.lock().unwrap() = true;
    app.models.screengrab.recording = true;
    app.tick(2_000);
    let settled = 2_000 + app.typed_config.timing.external_change.ceil() as u64 + 20;
    app.tick(settled);
    assert_eq!(
        step_state(&app),
        (1.0, 1.0),
        "recording active moves the disc to the recording glyph"
    );
    let next = assert_step_click_visit(&mut app, "screengrab", 2.0, 1.0, settled + 100);
    assert_eq!(
        step_state(&app),
        (1.0, 1.0),
        "action click during recording visits and returns to the recording glyph"
    );

    *recording.lock().unwrap() = false;
    app.models.screengrab.recording = false;
    app.tick(next + 100);
    app.tick(next + 100 + ext.ceil() as u64 + 20);
    assert_eq!(
        step_state(&app),
        (0.0, 0.0),
        "stopping recording returns the disc to the default slot"
    );

    let menu_open_at = next + 100 + ext.ceil() as u64 + 100;
    let (x3, y3) = step_point(&app, "screengrab", 3.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x3,
        y3,
        menu_open_at,
    );
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        x3,
        y3,
        menu_open_at + 10,
    );
    let menu_open_commit = menu_open_at + 10 + snap.ceil() as u64 + 10;
    app.tick(menu_open_commit);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
    assert_eq!(
        step_state(&app),
        (3.0, 3.0),
        "open settings menu holds the disc on the menu slot"
    );

    let visit_done =
        assert_step_click_visit(&mut app, "screengrab", 2.0, 3.0, menu_open_commit + 100);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
    assert!(
        app.panel_hub.is_open() && !app.live.panel.closing,
        "settings menu stays pinned while the disc visits another option"
    );
    assert_eq!(step_state(&app), (3.0, 3.0));

    let close_at = visit_done + 100;
    app.close_menu(close_at);
    assert_eq!(app.menus.open, None);
    app.tick(close_at + (ext / 2.0).ceil() as u64);
    let closing_display = app.models.step_live("screengrab").unwrap().display;
    assert!(
        closing_display > 0.0 && closing_display < 3.0,
        "closing the menu glides the disc from the settings slot"
    );
    app.tick(close_at + ext.ceil() as u64 + 20);
    assert_eq!(
        step_state(&app),
        (0.0, 0.0),
        "closing the menu never latches the menu or action slot"
    );
}

#[test]
fn screengrab_disc_visit_matches_wifi_and_bluetooth_across_orientations_and_menus() {
    for position in ["bottom-middle", "right-middle"] {
        for key in ["wifi", "bluetooth", "screengrab"] {
            let mut app = volume_app(&format!("visit-{position}-{key}"));
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position(position);
            if key == "screengrab" {
                app.models.screengrab.hidden = false;
            }
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, key, 1_000);
            app.tick(1_300);
            assert_eq!(app.panel_hub.current(), Some(key));
            let done = assert_step_click_visit(&mut app, key, 2.0, 0.0, 1_400);
            assert_step_drag_visit(&mut app, key, 0.0, 2.0, 0.0, done + 100);
        }
        for (key, menu_kind) in [
            ("wifi", MenuKind::Wifi),
            ("bluetooth", MenuKind::Bluetooth),
            ("screengrab", MenuKind::ScreengrabSettings),
        ] {
            let mut app = volume_app(&format!("menu-visit-{position}-{key}"));
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Show);
            app.commit_position(position);
            if key == "screengrab" {
                app.models.screengrab.hidden = false;
            }
            app.sync_model_visibility();
            app.tick(1_000);
            pointer_enter(&mut app, key, 1_000);
            app.tick(1_300);
            let (x3, y3) = step_point(&app, key, 3.0);
            send_pointer(
                &mut app,
                PointerKind::Press(PRIMARY_POINTER_BUTTON),
                x3,
                y3,
                1_400,
            );
            send_pointer(
                &mut app,
                PointerKind::Release(PRIMARY_POINTER_BUTTON),
                x3,
                y3,
                1_410,
            );
            let snap = app.typed_config.timing.step_snap;
            let ext = app.typed_config.timing.external_change;
            let commit = 1_410 + snap.ceil() as u64;
            app.tick(commit);
            assert_eq!(app.menus.open, Some(menu_kind), "{position} {key} menu");
            assert!(
                app.panel_hub.is_open() && !app.live.panel.closing,
                "{position} {key} panel stays pinned"
            );
            let step = app.models.step_live(key).unwrap();
            assert_eq!(step.display, 3.0);
            if key == "screengrab" {
                assert_eq!(step.target, 3.0);
                assert!(!step.is_animating());
            } else {
                assert_eq!(step.target, 0.0);
                assert!(step.is_animating());
                app.tick(commit + ext.ceil() as u64);
                let settled = app.models.step_live(key).unwrap();
                assert_eq!((settled.display, settled.target), (0.0, 0.0));
            }
            let close_at = commit + ext.ceil() as u64 + 100;
            app.close_menu(close_at);
            assert_eq!(app.menus.open, None);
            assert!(app.live.panel.closing);
            app.tick(close_at + ext.ceil() as u64 + 20);
            app.tick(close_at + app.typed_config.timing.pill_anim.ceil() as u64 + 20);
            assert!(!app.panel_hub.is_open());
            let settled = app.models.step_live(key).unwrap();
            assert_eq!((settled.display, settled.target), (0.0, 0.0));
        }
    }
}

#[test]
fn screengrab_visits_in_recording_settings_and_capture_modes_across_orientations() {
    use std::sync::{Arc, Mutex};
    struct RecordingDomain(Arc<Mutex<bool>>);
    impl tinshell_applets::domains::Domain for RecordingDomain {
        fn name(&self) -> &'static str {
            "screengrab"
        }
        fn members(&self) -> &'static [&'static str] {
            &["isRecording", "startRecording", "stopRecording"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "isRecording" => Ok(serde_json::json!(*self.0.lock().unwrap())),
                "startRecording" => {
                    *self.0.lock().unwrap() = true;
                    Ok(serde_json::Value::Null)
                }
                "stopRecording" => {
                    *self.0.lock().unwrap() = false;
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    for position in ["bottom-middle", "right-middle"] {
        let mut app = volume_app(&format!("screengrab-modes-{position}"));
        let recording = Arc::new(Mutex::new(false));
        let mut backend = tinshell_applets::Backend::empty();
        backend.register_domain(Box::new(RecordingDomain(recording.clone())));
        app.backend = backend;
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position(position);
        app.models.screengrab.hidden = false;
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, "screengrab", 1_000);
        app.tick(1_300);
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;

        *recording.lock().unwrap() = true;
        app.models.screengrab.recording = true;
        app.tick(1_400);
        app.tick(1_400 + ext.ceil() as u64 + 20);
        let step = app.models.step_live("screengrab").unwrap();
        assert_eq!((step.display, step.target), (1.0, 1.0));
        let done = assert_step_click_visit(&mut app, "screengrab", 2.0, 1.0, 1_800);
        assert_eq!(app.menus.open, None);
        assert_eq!(
            (
                app.models.step_live("screengrab").unwrap().display,
                app.models.step_live("screengrab").unwrap().target
            ),
            (1.0, 1.0),
            "recording focus visits and returns to the recording glyph"
        );

        let settings_at = done + 100;
        let (x3, y3) = step_point(&app, "screengrab", 3.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x3,
            y3,
            settings_at,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x3,
            y3,
            settings_at + 10,
        );
        let settings_commit = settings_at + 10 + snap.ceil() as u64;
        app.tick(settings_commit);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        app.tick(settings_commit + ext.ceil() as u64 + 20);
        let step = app.models.step_live("screengrab").unwrap();
        assert_eq!(
            (step.display, step.target),
            (1.0, 1.0),
            "recording glyph wins while settings menu is open"
        );
        let settings_done = assert_step_click_visit(
            &mut app,
            "screengrab",
            2.0,
            1.0,
            settings_commit + ext.ceil() as u64 + 100,
        );
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        app.close_menu(settings_done + 100);
        app.tick(settings_done + 100 + ext.ceil() as u64 + 20);
        assert_eq!(
            (
                app.models.step_live("screengrab").unwrap().display,
                app.models.step_live("screengrab").unwrap().target
            ),
            (1.0, 1.0),
            "closing settings while recording returns to the recording glyph"
        );
        *recording.lock().unwrap() = false;
        app.models.screengrab.recording = false;
        let stop_at = settings_done + 100 + ext.ceil() as u64 + 100;
        app.tick(stop_at);
        app.tick(stop_at + ext.ceil() as u64 + 20);
        let step = app.models.step_live("screengrab").unwrap();
        assert_eq!((step.display, step.target), (0.0, 0.0));

        let mut app = volume_app(&format!("screengrab-capture-modes-{position}"));
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Show);
        app.commit_position(position);
        app.models.screengrab.hidden = false;
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, "screengrab", 1_000);
        app.tick(1_300);
        let snap = app.typed_config.timing.step_snap;
        let ext = app.typed_config.timing.external_change;
        let (x0, y0) = step_point(&app, "screengrab", 0.0);
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            1_400,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            x0,
            y0,
            1_410,
        );
        let still_commit = 1_410 + snap.ceil() as u64;
        app.tick(still_commit);
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(!app.menus.capture_video);
        let video_done = assert_step_click_visit(
            &mut app,
            "screengrab",
            1.0,
            0.0,
            still_commit + ext.ceil() as u64 + 100,
        );
        assert_eq!(app.menus.open, Some(MenuKind::ScreengrabCapture));
        assert!(app.menus.capture_video);
        assert!(app.panel_hub.is_open() && !app.live.panel.closing);
        let close_at = video_done + 100;
        app.tick(close_at + snap.ceil() as u64);
        app.close_menu(close_at + snap.ceil() as u64);
        assert_eq!(app.menus.open, None);
        assert!(app.live.panel.closing);
        app.tick(
            close_at + snap.ceil() as u64 + app.typed_config.timing.pill_anim.ceil() as u64 + 20,
        );
        assert!(!app.panel_hub.is_open());
        let step = app.models.step_live("screengrab").unwrap();
        assert_eq!((step.display, step.target), (0.0, 0.0));
    }
}

#[test]
fn power_action_click_keeps_disc_at_default_without_skipping_the_action() {
    use std::sync::{Arc, Mutex};
    struct PowerDomain(Arc<Mutex<Vec<serde_json::Value>>>);
    impl tinshell_applets::domains::Domain for PowerDomain {
        fn name(&self) -> &'static str {
            "power"
        }
        fn members(&self) -> &'static [&'static str] {
            &["executePowerAction", "isInhibitActive"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            if member == "executePowerAction" {
                self.0
                    .lock()
                    .unwrap()
                    .push(serde_json::Value::Array(args.to_vec()));
            }
            Ok(serde_json::Value::Null)
        }
    }
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut app = volume_app("power-disc");
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(PowerDomain(calls.clone())));
    app.backend = backend;
    let geometry = app.row.geometry().clone();
    let (x, y) = step_point(&app, "power", 2.0);
    let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
    app.models.pointer_drag = Some(crate::applet_live::PanelPointer {
        name: "power".into(),
        press_coord: coord,
        anchor_value: 0.0,
        anchor_centre: coord,
        start_display: 0.0,
        start_muted: false,
        dragging: false,
        from_touch: false,
        origin: PanelOrigin::Pointer,
    });
    app.finish_panel_drag(x, y, 1_000.0);
    assert!(
        calls.lock().unwrap().is_empty(),
        "power action fired before the generic snap commit"
    );
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    app.tick(1_000 + snap.ceil() as u64);
    assert!(calls.lock().unwrap().iter().any(|call| {
        call.as_array()
            .is_some_and(|args| args.first().and_then(serde_json::Value::as_str) == Some("reboot"))
    }));
    let step = app.models.step_live("power").expect("power step");
    assert_eq!(step.target, 0.0);
    assert!((step.display - 2.0).abs() < 0.001);
    assert!(step.is_animating());
    app.tick(1_000 + snap.ceil() as u64 + ext.ceil() as u64 + 20);
    let step = app.models.step_live("power").expect("power step");
    assert_eq!((step.display, step.target), (0.0, 0.0));
    assert!(!step.is_animating());
}

#[test]
fn power_disc_drag_selects_option_and_commits_on_release() {
    use std::sync::{Arc, Mutex};
    struct PowerDomain(Arc<Mutex<Vec<serde_json::Value>>>);
    impl tinshell_applets::domains::Domain for PowerDomain {
        fn name(&self) -> &'static str {
            "power"
        }
        fn members(&self) -> &'static [&'static str] {
            &["executePowerAction", "isInhibitActive"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            if member == "executePowerAction" {
                self.0
                    .lock()
                    .unwrap()
                    .push(serde_json::Value::Array(args.to_vec()));
            }
            Ok(serde_json::Value::Null)
        }
    }
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut app = volume_app("power-drag");
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(PowerDomain(calls.clone())));
    app.backend = backend;
    app.set_screen_size(1440.0, 900.0);
    app.commit_position("bottom-middle");
    app.apply_overflow_mode(OverflowMode::Show);
    app.sync_model_visibility();
    app.tick(1_000);
    pointer_enter(&mut app, "power", 1_000);
    app.tick(1_300);
    assert_eq!(app.panel_hub.current(), Some("power"));
    let (x0, y0) = step_point(&app, "power", 0.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x0,
        y0,
        1_400,
    );
    let mut now = 1_410;
    let mut last = (x0, y0);
    let mut previous = 0.0f64;
    for target in [0.8, 1.6, 2.4, 3.0] {
        let (mx, my) = step_point(&app, "power", target);
        send_pointer(&mut app, PointerKind::Motion, mx, my, now);
        let dragged = app.models.step_live("power").expect("power step").display;
        assert!(
            dragged > previous + 0.5,
            "power drag did not advance toward {target}: {dragged}"
        );
        assert!(
            (dragged - target).abs() < 0.3,
            "power drag stopped following pointer at {target}: {dragged}"
        );
        previous = dragged;
        app.tick(now + 32);
        app.tick(now + 64);
        let held = app.models.step_live("power").expect("power step").display;
        assert!(
            (held - dragged).abs() < 0.001,
            "power disc returned mid-drag: {dragged} -> {held}"
        );
        assert!(calls.lock().unwrap().is_empty(), "power fired during drag");
        last = (mx, my);
        now += 100;
    }
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        last.0,
        last.1,
        now,
    );
    assert!(
        calls.lock().unwrap().is_empty(),
        "power action fired before release snap commit"
    );
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    let commit = now + snap.ceil() as u64;
    app.tick(commit);
    assert!(
        calls.lock().unwrap().iter().any(|call| {
            call.as_array().is_some_and(|args| {
                args.first().and_then(serde_json::Value::as_str) == Some("shutdown")
            })
        }),
        "power drag release did not commit selected action"
    );
    let step = app.models.step_live("power").expect("power step");
    assert_eq!(step.target, 0.0, "power drag did not target resting slot");
    assert!((step.display - 3.0).abs() < 0.001);
    assert!(step.is_animating());
    app.tick(commit + (ext / 2.0).ceil() as u64);
    let mid = app.models.step_live("power").unwrap().display;
    assert!(mid > 0.0 && mid < 3.0, "power return glide jumped: {mid}");
    app.tick(commit + ext.ceil() as u64 + 20);
    let settled = app.models.step_live("power").unwrap();
    assert_eq!((settled.display, settled.target), (0.0, 0.0));
    assert!(!settled.is_animating());
}

#[test]
fn menu_open_hover_reaches_other_applets_while_pinned_panel_stays() {
    for (pinned, menu_kind, step) in [
        ("wifi", MenuKind::Wifi, 3usize),
        ("bluetooth", MenuKind::Bluetooth, 3),
        ("screengrab", MenuKind::ScreengrabSettings, 3),
    ] {
        let mut app = volume_app(&format!("menu-hover-reach-{pinned}"));
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, pinned, 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some(pinned));
        app.run_step_action(pinned, step, 1_300);
        assert_eq!(app.menus.open, Some(menu_kind));
        assert_eq!(app.panel_hub.current(), Some(pinned));
        let (x, y) = point_for(&app, "volume");
        send_pointer(&mut app, PointerKind::Motion, x, y, 1_400);
        assert_eq!(
            app.router.hover_target.as_deref(),
            Some("volume"),
            "{menu_kind:?}: pointer route reaches the hovered applet"
        );
        assert!(
            app.row.cursor_inside().contains("volume"),
            "{menu_kind:?}: hover state reaches the hovered applet"
        );
        app.tick(1_500);
        assert_eq!(app.menus.open, Some(menu_kind));
        assert_eq!(
            app.panel_hub.current(),
            Some(pinned),
            "{menu_kind:?}: pinned panel stays"
        );
        app.close_menu(1_600);
        let mut now = 1_600u64;
        let mut guard = 0;
        while app.panel_hub.is_open() {
            now = app.next_deadline_ms().expect("panel close deadline");
            app.tick(now);
            guard += 1;
            assert!(guard < 60, "{menu_kind:?}: panel close did not settle");
        }
        send_pointer(&mut app, PointerKind::Motion, x, y, now + 10);
        app.tick(now + 20);
        assert_eq!(
            app.panel_hub.current(),
            Some("volume"),
            "{menu_kind:?}: hover resumes without a leave after the menu closes"
        );
    }
}

#[test]
fn lock_session_action_click_keeps_disc_at_default_and_toggles_notifications() {
    use std::sync::{Arc, Mutex};
    struct NotificationsDomain(Arc<Mutex<Vec<bool>>>);
    impl tinshell_applets::domains::Domain for NotificationsDomain {
        fn name(&self) -> &'static str {
            "notifications"
        }
        fn members(&self) -> &'static [&'static str] {
            &["isDndEnabled", "setDnd"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            if member == "setDnd" {
                let desired = args[0].as_bool().expect("bool setDnd argument");
                self.0.lock().unwrap().push(desired);
                return Ok(serde_json::Value::Bool(desired));
            }
            Ok(serde_json::Value::Bool(false))
        }
    }
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut app = volume_app("lock-session-disc");
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(NotificationsDomain(calls.clone())));
    app.backend = backend;
    let geometry = app.row.geometry().clone();
    let (x, y) = step_point(&app, "lockSession", 1.0);
    let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
    app.models.pointer_drag = Some(crate::applet_live::PanelPointer {
        name: "lockSession".into(),
        press_coord: coord,
        anchor_value: 0.0,
        anchor_centre: coord,
        start_display: 0.0,
        start_muted: false,
        dragging: false,
        from_touch: false,
        origin: PanelOrigin::Pointer,
    });
    app.finish_panel_drag(x, y, 1_000.0);
    assert!(
        calls.lock().unwrap().is_empty(),
        "lockSession action fired before the generic snap commit"
    );
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    app.tick(1_000 + snap.ceil() as u64);
    assert_eq!(calls.lock().unwrap().as_slice(), &[true]);
    assert!(app.models.lock_session.dnd_enabled);
    let step = app
        .models
        .step_live("lockSession")
        .expect("lockSession step");
    assert_eq!(step.target, 0.0);
    assert!((step.display - 1.0).abs() < 0.001);
    assert!(step.is_animating());
    app.tick(1_000 + snap.ceil() as u64 + ext.ceil() as u64 + 20);
    let step = app
        .models
        .step_live("lockSession")
        .expect("lockSession step");
    assert_eq!((step.display, step.target), (0.0, 0.0));
    assert!(!step.is_animating());
}

#[test]
fn lock_session_disc_drag_selects_option_and_commits_on_release() {
    use std::sync::{Arc, Mutex};
    struct NotificationsDomain(Arc<Mutex<Vec<bool>>>);
    impl tinshell_applets::domains::Domain for NotificationsDomain {
        fn name(&self) -> &'static str {
            "notifications"
        }
        fn members(&self) -> &'static [&'static str] {
            &["isDndEnabled", "setDnd"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            if member == "setDnd" {
                let desired = args[0].as_bool().expect("bool setDnd argument");
                self.0.lock().unwrap().push(desired);
                return Ok(serde_json::Value::Bool(desired));
            }
            Ok(serde_json::Value::Bool(false))
        }
    }
    let dnd_calls = Arc::new(Mutex::new(Vec::new()));
    let mut app = volume_app("lock-drag");
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(NotificationsDomain(dnd_calls.clone())));
    app.backend = backend;
    app.set_screen_size(1440.0, 900.0);
    app.commit_position("bottom-middle");
    app.apply_overflow_mode(OverflowMode::Show);
    app.sync_model_visibility();
    app.tick(1_000);
    pointer_enter(&mut app, "lockSession", 1_000);
    app.tick(1_300);
    assert_eq!(app.panel_hub.current(), Some("lockSession"));
    let (x0, y0) = step_point(&app, "lockSession", 0.0);
    send_pointer(
        &mut app,
        PointerKind::Press(PRIMARY_POINTER_BUTTON),
        x0,
        y0,
        1_400,
    );
    let mut now = 1_410;
    let mut last = (x0, y0);
    let mut previous = 0.0f64;
    for target in [0.3, 0.7, 1.0, 1.3] {
        let (mx, my) = step_point(&app, "lockSession", target);
        send_pointer(&mut app, PointerKind::Motion, mx, my, now);
        let dragged = app
            .models
            .step_live("lockSession")
            .expect("lockSession step")
            .display;
        assert!(
            dragged > previous,
            "lockSession drag did not advance toward {target}: {dragged}"
        );
        assert!(
            (dragged - target).abs() < 0.2,
            "lockSession drag stopped following pointer at {target}: {dragged}"
        );
        previous = dragged;
        app.tick(now + 32);
        app.tick(now + 64);
        let held = app
            .models
            .step_live("lockSession")
            .expect("lockSession step")
            .display;
        assert!(
            (held - dragged).abs() < 0.001,
            "lockSession disc returned mid-drag: {dragged} -> {held}"
        );
        assert!(dnd_calls.lock().unwrap().is_empty());
        last = (mx, my);
        now += 100;
    }
    send_pointer(
        &mut app,
        PointerKind::Release(PRIMARY_POINTER_BUTTON),
        last.0,
        last.1,
        now,
    );
    assert!(
        dnd_calls.lock().unwrap().is_empty(),
        "lockSession action fired before release snap commit"
    );
    let snap = app.typed_config.timing.step_snap;
    let ext = app.typed_config.timing.external_change;
    let commit = now + snap.ceil() as u64;
    app.tick(commit);
    assert_eq!(dnd_calls.lock().unwrap().as_slice(), &[true]);
    assert!(app.models.lock_session.dnd_enabled);
    let step = app
        .models
        .step_live("lockSession")
        .expect("lockSession step");
    assert_eq!(step.target, 0.0);
    assert!((step.display - 1.0).abs() < 0.001);
    assert!(step.is_animating());
    app.tick(commit + (ext / 2.0).ceil() as u64);
    let mid = app
        .models
        .step_live("lockSession")
        .expect("lockSession step")
        .display;
    assert!(
        mid > 0.0 && mid < 1.0,
        "lockSession return glide jumped: {mid}"
    );
    app.tick(commit + ext.ceil() as u64 + 20);
    let settled = app
        .models
        .step_live("lockSession")
        .expect("lockSession step");
    assert_eq!((settled.display, settled.target), (0.0, 0.0));
    assert!(!settled.is_animating());
}

#[test]
fn lock_session_option_and_disc_glyphs_map_all_states() {
    let mut app = app("lock-session-glyphs");
    let config = app.typed_config.clone();
    let icons = &config.appearance.icons;
    assert_eq!(icons.notifications, "\u{f0f3}");
    assert_eq!(icons.notifications_blocked, "\u{f1f6}");
    assert_eq!(icons.lock_session_disc_glyph(false, false), "\u{f033f}");
    assert_eq!(icons.lock_session_disc_glyph(false, true), "\u{f16ac}");
    assert_eq!(icons.lock_session_disc_glyph(true, false), "\u{f033e}");
    assert_eq!(icons.lock_session_disc_glyph(true, true), "\u{f16a9}");
    let danger = config.appearance.menu.danger;
    let normal_disc = crate::config::ConfigColour {
        rgb: [0.9, 0.9, 0.9],
        alpha: 1.0,
    };
    assert_eq!(config.lock_session_disc_colour(false, false), normal_disc);
    assert_eq!(config.lock_session_disc_colour(false, true), danger);
    assert_eq!(config.lock_session_disc_colour(true, false), danger);
    assert_eq!(config.lock_session_disc_colour(true, true), danger);
    let step_colours = &config.appearance.step_colours.lock_session;
    assert_eq!(
        config.lock_session_step_colour(0, false, false),
        normal_disc
    );
    assert_eq!(config.lock_session_step_colour(0, false, true), normal_disc);
    assert!(config.lock_session_option_matches_disc(false, false, "\u{f033f}", normal_disc));
    assert!(config.lock_session_option_matches_disc(true, false, "\u{f033e}", danger));
    assert!(!config.lock_session_option_matches_disc(false, true, "\u{f033f}", normal_disc));
    assert!(!config.lock_session_option_matches_disc(true, true, "\u{f033e}", danger));
    assert!(!config.lock_session_option_matches_disc(false, false, "\u{f033f}", danger));
    assert_eq!(config.lock_session_step_colour(0, true, false), danger);
    assert_eq!(config.lock_session_step_colour(0, true, true), danger);
    assert_eq!(
        config.lock_session_step_colour(1, false, false),
        step_colours[1]
    );
    assert_eq!(config.lock_session_step_colour(1, false, true), danger);
    assert_eq!(config.lock_session_step_colour(1, true, true), danger);
    assert_eq!(
        config.lock_session_step_colour(2, true, true),
        step_colours[2]
    );
    assert_eq!(
        config.lock_session_step_colour(3, true, true),
        step_colours[3]
    );
    for (inhibit, dnd_enabled, expected) in [
        (false, false, "\u{f033f}"),
        (false, true, "\u{f16ac}"),
        (true, false, "\u{f033e}"),
        (true, true, "\u{f16a9}"),
    ] {
        app.models.lock_session.inhibit = inhibit;
        app.models.lock_session.dnd_enabled = dnd_enabled;
        let sample = app
            .models
            .step_sample("lockSession", &config, 0.0, 0.0, None);
        assert_eq!(
            sample.icon,
            crate::live::StepIcon::LockSession {
                inhibit,
                dnd_enabled,
            }
        );
        assert_eq!(
            app.typed_config
                .appearance
                .icons
                .lock_session_disc_glyph(inhibit, dnd_enabled),
            expected
        );
    }

    app.models.lock_session.inhibit = false;
    app.models.lock_session.dnd_enabled = false;
    let initial = app.models.step_emojis("lockSession", &config);
    assert_eq!(initial[0], "\u{f033f}");
    assert_eq!(initial[1], "\u{f0f3}");
    assert_eq!(initial[2], icons.lock);
    assert_eq!(initial[3], icons.logout);
    app.models.lock_session.inhibit = true;
    let locked = app.models.step_emojis("lockSession", &config);
    assert_eq!(locked[0], "\u{f033e}");
    assert_eq!(locked[1], "\u{f0f3}");
    app.models.lock_session.dnd_enabled = true;
    let locked_blocked = app.models.step_emojis("lockSession", &config);
    assert_eq!(locked_blocked[0], "\u{f033e}");
    assert_eq!(locked_blocked[1], "\u{f1f6}");
    app.models.lock_session.inhibit = false;
    let unlocked_blocked = app.models.step_emojis("lockSession", &config);
    assert_eq!(unlocked_blocked[0], "\u{f033f}");
    assert_eq!(unlocked_blocked[1], "\u{f1f6}");
    app.models.lock_session.dnd_enabled = false;
    let state_path = app.env.paths.state_file("notifications", "state.json");

    app.run_step_action("lockSession", 1, 1_000);
    assert!(app.models.lock_session.dnd_enabled);
    let blocked = app.models.step_emojis("lockSession", &app.typed_config);
    assert_eq!(blocked[1], "\u{f1f6}");
    assert_eq!(blocked[0], initial[0]);
    assert_eq!(blocked[2], initial[2]);
    assert_eq!(blocked[3], initial[3]);
    let sample = app
        .models
        .step_sample("lockSession", &app.typed_config, 1_000.0, 0.0, None);
    assert_eq!(sample.steps[1], "\u{f1f6}");
    assert_eq!(
        sample.icon,
        crate::live::StepIcon::LockSession {
            inhibit: false,
            dnd_enabled: true,
        }
    );
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["dndEnabled"], serde_json::Value::Bool(true));

    app.run_step_action("lockSession", 1, 2_000);
    assert!(!app.models.lock_session.dnd_enabled);
    let allowed = app.models.step_emojis("lockSession", &app.typed_config);
    assert_eq!(allowed[1], "\u{f0f3}");
    assert_eq!(allowed[0], initial[0]);
    assert_eq!(allowed[2], initial[2]);
    assert_eq!(allowed[3], initial[3]);
    let sample = app
        .models
        .step_sample("lockSession", &app.typed_config, 2_000.0, 0.0, None);
    assert_eq!(sample.steps[1], "\u{f0f3}");
    assert_eq!(
        sample.icon,
        crate::live::StepIcon::LockSession {
            inhibit: false,
            dnd_enabled: false,
        }
    );
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored["dndEnabled"], serde_json::Value::Bool(false));
}

#[test]
fn lock_session_reflects_external_dnd_state_and_pushed_updates() {
    let mut app = app("lock-session-dnd-external");
    app.backend = tinshell_applets::Backend::for_paths(&app.env.paths);
    let state_path = app.env.paths.state_file("notifications", "state.json");

    match app
        .backend
        .call("notifications", "setDnd", &[serde_json::json!(true)])
    {
        tinshell_ipc::applets::AppletEnvelope::Ok(value) => {
            assert_eq!(value, serde_json::json!(true));
        }
        other => panic!("unexpected setDnd reply {other:?}"),
    }
    assert!(!app.models.lock_session.dnd_enabled);
    app.backend_poll_deadlines.clear();
    app.backend_poll_deadlines
        .insert("lockSession".to_string(), 5_000);
    app.poll_backend(1_000);
    assert!(app.models.lock_session.dnd_enabled);
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[1],
        "\u{f1f6}"
    );

    std::fs::write(
        &state_path,
        "{\n  \"version\": 1,\n  \"dndEnabled\": false\n}\n",
    )
    .unwrap();
    app.models.lock_session.apply_dnd_state(true);
    app.backend_poll_deadlines
        .insert("lockSession".to_string(), 900);
    app.poll_backend(1_000);
    assert!(!app.models.lock_session.dnd_enabled);
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[1],
        "\u{f0f3}"
    );

    std::fs::write(
        &state_path,
        "{\n  \"version\": 1,\n  \"dndEnabled\": true\n}\n",
    )
    .unwrap();
    app.models.lock_session.apply_dnd_state(false);
    app.open_panel_from_route("lockSession", PanelOrigin::Pointer, 3_000.0, false);
    assert!(app.models.lock_session.dnd_enabled);
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[1],
        "\u{f1f6}"
    );
}

#[test]
fn hovering_another_applet_keeps_menu_pinned_panel_open() {
    for (pinned, menu_kind) in [("wifi", MenuKind::Wifi), ("bluetooth", MenuKind::Bluetooth)] {
        let mut app = volume_app(&format!("menu-pin-hover-{pinned}"));
        app.sync_model_visibility();
        app.tick(1_000);
        pointer_enter(&mut app, pinned, 1_000);
        app.tick(1_300);
        assert_eq!(app.panel_hub.current(), Some(pinned));
        app.run_step_action(pinned, 3, 1_300);
        assert_eq!(app.menus.open, Some(menu_kind));
        assert_eq!(app.panel_hub.current(), Some(pinned));
        let (x, y) = point_for(&app, "volume");
        send_pointer(&mut app, PointerKind::Motion, x, y, 1_400);
        app.tick(1_500);
        assert_eq!(app.menus.open, Some(menu_kind), "menu stays open");
        assert_eq!(
            app.panel_hub.current(),
            Some(pinned),
            "hovering another applet keeps the pinned panel"
        );
        assert!(!app.live.panel.closing, "pinned panel does not close");
        assert_eq!(app.live.panel.name.as_deref(), Some(pinned));
        app.close_menu(1_600);
        app.tick(1_750);
        app.tick(1_900);
        assert!(!app.panel_hub.is_open());
        pointer_leave(&mut app, 1_950);
        pointer_enter(&mut app, "volume", 2_300);
        assert_eq!(
            app.panel_hub.current(),
            Some("volume"),
            "hover swap resumes after the menu closes"
        );
    }
}

#[test]
fn dock_external_openers_and_hyprctl_route_through_injected_runner() {
    let mut app = app("external-runner");
    let fake = crate::runner::tests::FakeRunner::new();
    let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
        std::sync::Arc::new(fake.clone());
    app.external = external.clone();
    app.models.external = Some(external);
    let home = app.env.paths.home.clone();
    app.run_step_action("screengrab", 2, 1_000);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let calls = fake.calls();
        if let Some(call) = calls.iter().find(|call| call.program == "xdg-open") {
            let expected = home.join("Pictures/ScreenCaptures");
            assert_eq!(call.args, vec![expected.to_string_lossy().to_string()]);
            assert!(
                call.args[0].starts_with(&home.to_string_lossy().to_string()),
                "screengrab folder escaped the isolated home: {:?}",
                call.args
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "screengrab opener never reached the fake runner"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.run_step_action("media", 1, 2_000);
    assert!(
        fake.calls().iter().any(|call| call.program == "hyprctl"),
        "media step did not use the injected runner"
    );
}

#[test]
fn parked_overflow_recording_blink_pulses_the_caret() {
    let mut app = app("parked-blink");
    app.apply_overflow_mode(OverflowMode::Hide);
    app.models.screengrab.recording = true;
    app.models.screengrab.attention = true;
    app.models.screengrab.start_ms = Some(0.0);
    app.host_now_ms = 300;
    app.host_anchor_ms = 300;
    app.refresh_live_samples();
    let sample = app.samples.get("overflow").unwrap();
    let Some(crate::render::LiveVisual::Step(step)) = &sample.visual else {
        panic!("overflow step sample missing");
    };
    assert!(
        matches!(step.icon, crate::live::StepIcon::Overflow { recording_pulse: Some(pulse), .. } if pulse > 0.0)
    );

    app.apply_overflow_mode(OverflowMode::Show);
    app.row.set_applet_hidden("screengrab", false);
    app.row.cursor_enter("screengrab", 400.0);
    app.refresh_live_samples();
    let sample = app.samples.get("overflow").unwrap();
    let Some(crate::render::LiveVisual::Step(step)) = &sample.visual else {
        panic!("overflow step sample missing");
    };
    assert!(matches!(
        step.icon,
        crate::live::StepIcon::Overflow {
            recording_pulse: None,
            ..
        }
    ));
}

#[test]
fn capture_hides_dock_waits_eighty_ms_and_restores_on_early_recorder_exit() {
    use std::sync::{Arc, Mutex};
    struct ScreengrabDomain {
        recording: Arc<Mutex<bool>>,
    }
    impl tinshell_applets::domains::Domain for ScreengrabDomain {
        fn name(&self) -> &'static str {
            "screengrab"
        }
        fn members(&self) -> &'static [&'static str] {
            &["isRecording", "startRecording", "stopRecording"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "isRecording" => Ok(serde_json::json!(*self.recording.lock().unwrap())),
                "startRecording" => {
                    *self.recording.lock().unwrap() = true;
                    Ok(serde_json::Value::Null)
                }
                "stopRecording" => {
                    *self.recording.lock().unwrap() = false;
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    let mut app = app("capture-video");
    app.config
        .set_live("screengrab.showDock", serde_json::json!(false));
    app.sync_config();
    app.notify_command = std::path::PathBuf::from("/bin/true");
    let recording = Arc::new(Mutex::new(false));
    let mut backend = tinshell_applets::Backend::empty();
    backend.register_domain(Box::new(ScreengrabDomain {
        recording: recording.clone(),
    }));
    app.backend = backend;
    assert!(matches!(
        app.run_capture("fullscreen", true, 0.0, false),
        crate::app::CaptureOutcome::Pending { video: true, .. }
    ));
    assert!(!app.row.is_dock_visible());
    app.tick(79);
    assert!(
        !*recording.lock().unwrap(),
        "recorder waits for the hide settle"
    );
    app.tick(80);
    assert!(*recording.lock().unwrap());
    assert!(app.models.screengrab.recording);
    assert!(
        !app.row.is_dock_visible(),
        "dock stays hidden while recording"
    );
    *recording.lock().unwrap() = false;
    app.tick(600);
    assert!(app.row.is_dock_visible(), "dead recorder restores the dock");
    assert!(!app.models.screengrab.recording);
}

#[test]
fn menu_spinner_rotates_on_frame_deadlines_and_changes_menu_fingerprint() {
    let mut app = app("menu-spin");
    app.menus.open = Some(MenuKind::Wifi);
    app.models.wifi.enabled = true;
    app.models.wifi.connecting = Some("FixtureNet".to_string());
    app.sync_open_menu_panel();
    app.update_menu_spinner(0);
    app.refresh_live_samples();
    let start_angle = app.menu_spinner.angle();
    let start_fp = app.menu_fingerprint;
    assert!(start_angle > 0.0);
    let deadline = app.next_deadline_ms().expect("spinner frame deadline");
    assert!(deadline <= 17, "unexpected deadline {deadline}");
    app.tick(16);
    assert!(app.menu_spinner.angle() > start_angle);
    assert_ne!(app.menu_fingerprint, start_fp);
    app.models.wifi.connecting = None;
    app.tick(32);
    assert!(app.menu_spinner.is_active(), "ease-back still runs");
    app.tick(400);
    assert_eq!(app.menu_spinner.angle(), 0.0);
    assert!(!app.menu_spinner.is_active());
}

#[test]
fn screengrab_settings_pointer_hover_tracks_every_option_row() {
    let mut app = app("settings-hover");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    let clickable: Vec<usize> = app
        .live_menu_model()
        .unwrap()
        .bindings
        .iter()
        .enumerate()
        .filter(|(_, binding)| binding.body.is_some() || binding.trailing.is_some())
        .map(|(index, _)| index)
        .collect();
    assert!(clickable.len() >= 10, "settings menu exposes option rows");
    for (step, index) in clickable.into_iter().enumerate() {
        scroll_menu_to_row(&mut app, index);
        let (x, y) = menu_row_point(&app, index);
        menu_motion(&mut app, x, y, 1_000 + step as u64 * 20);
        assert_eq!(app.menus.hovered_row, Some(index), "pointer row {index}");
        let model = app.live_menu_model().expect("settings model");
        assert!(model.rows[index].hovered, "row {index} glow flag");
    }
}

#[test]
fn screengrab_settings_row_after_save_folder_glows_without_scrolling() {
    let mut app = app("settings-row-after-save-folder");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.menus.scroll = 0.0;
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    let model = app.live_menu_model().expect("settings model");
    let save_folder = model
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::Entry { .. }))
        .expect("save folder entry row");
    let option = save_folder + 1;
    assert!(
        matches!(model.rows[option].kind, crate::menu::RowKind::Menu { .. }),
        "clickable option row follows the save folder entry"
    );
    let plain = render_menu_frame(&mut app, 2.0);
    let (x0, y0) = menu_row_point(&app, save_folder);
    menu_motion(&mut app, x0, y0, 1_000);
    assert_eq!(app.menus.hovered_row, Some(save_folder));
    let entry_frame = render_menu_frame(&mut app, 2.0);
    let (x1, y1) = menu_row_point(&app, option);
    menu_motion(&mut app, x1, y1, 1_020);
    assert_eq!(app.menus.hovered_row, Some(option));
    let model = app.live_menu_model().expect("settings model");
    assert!(model.rows[option].hovered, "row after save folder hovered");
    assert!(!model.rows[save_folder].hovered);
    let option_frame = render_menu_frame(&mut app, 2.0);
    assert_ne!(option_frame, plain, "option row changes painted pixels");
    assert_ne!(option_frame, entry_frame, "option row paints its own glow");
}

#[test]
fn overflowing_menus_scroll_by_wheel_and_paint_thin_scrollbar() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut wifi = long_wifi_menu_app("menu-wheel-wifi");
    let mut bluetooth = app("menu-wheel-bluetooth");
    bluetooth.backend = fake_menu_backend(&calls);
    bluetooth.menus.open = Some(MenuKind::Bluetooth);
    bluetooth.models.bluetooth.enabled = true;
    bluetooth.models.bluetooth.devices = (0..10)
        .map(|index| crate::menu::BtDevice {
            path: format!("/dev/device{index}"),
            name: format!("Device{index}"),
            icon: "audio-headset".into(),
            connected: false,
            paired: true,
            trusted: true,
        })
        .collect();
    bluetooth.menus.panel_rect = None;
    bluetooth.sync_open_menu_panel();
    bluetooth.register_window(WindowId(9), DockWindowRole::Menu);
    let mut settings = app("menu-wheel-settings");
    settings.backend = fake_menu_backend(&calls);
    settings.menus.open = Some(MenuKind::ScreengrabSettings);
    settings.sync_open_menu_panel();
    settings.register_window(WindowId(9), DockWindowRole::Menu);

    for app in [&mut wifi, &mut bluetooth, &mut settings] {
        app.backend_poll_deadlines
            .insert("wifiMenu".to_string(), u64::MAX / 2);
        app.backend_poll_deadlines
            .insert("bluetoothMenu".to_string(), u64::MAX / 2);
        app.refresh_live_samples();
        let model = app.live_menu_model().expect("menu model");
        assert!(model.rows.len() > app.typed_config.appearance.menu.max_rows);
        let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let right = panel.x + panel.width - crate::menu::MENU_PAD;
        let before = render_menu_frame(app, 2.0);
        let fingerprint = app.menu_fingerprint;
        menu_motion(app, right - 1.0, clip_top + 20.0, 1_000);
        assert_eq!(
            app.menu_fingerprint, fingerprint,
            "proximity starts the 160 ms transition before the first frame"
        );
        let deadline = app
            .menus
            .scrollbar
            .next_deadline_ms(1_000.0, app.typed_config.timing.framerate)
            .expect("scrollbar frame deadline");
        assert!(
            deadline > 1_000.0 && deadline <= 1_032.0,
            "deadline {deadline}"
        );
        let host_deadline = app.next_deadline_ms().expect("host deadline");
        assert!(host_deadline <= deadline.ceil() as u64);
        app.tick(deadline.ceil() as u64);
        assert!(app.menus.scrollbar.factor() > 0.0);
        assert_ne!(
            app.menu_fingerprint, fingerprint,
            "proximity transition advances the menu fingerprint"
        );
        let transition_frame = render_menu_frame(app, 2.0);
        assert_eq!(
            transition_frame, before,
            "proximity keeps the shared thin scrollbar strip"
        );
        app.tick(1_200);
        assert!(app.menus.scrollbar.factor() >= 0.999);
        assert!(
            app.menus
                .scrollbar
                .next_deadline_ms(1_200.0, app.typed_config.timing.framerate)
                .is_none(),
            "settled scrollbar schedules no idle frames"
        );
        let state = crate::menu::menu_scroll_state(&model.rows, panel, app.menus.scroll);
        let layout = app
            .menus
            .scrollbar
            .layout(panel, &state)
            .expect("overflow scrollbar visible");
        assert_eq!(
            layout.thumb.width,
            tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH,
            "shared dock menu scrollbar paints only the thin strip"
        );
        let thumb_mid = tinshell_draw::Point::new(
            layout.thumb.x + layout.thumb.width / 2.0,
            layout.thumb.y + layout.thumb.height / 2.0,
        );
        assert_eq!(
            app.menus.scrollbar.hit_test(panel, &state, thumb_mid),
            None,
            "shared dock menu scrollbar stays visual-only"
        );
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(9),
                kind: PointerKind::Axis { dx: 0.0, dy: 90.0 },
                source: RuntimeInputSource::Pointer,
                x: panel.x + crate::menu::MENU_PAD + 40.0,
                y: clip_top + 20.0,
                modifiers: Default::default(),
                serial: None,
            },
            1_300,
        );
        assert!(app.menus.scroll > 0.0, "wheel scrolls the overflowing menu");
        app.tick(1_500);
        assert!(app.menus.scrollbar.factor() <= 0.001);
        assert!(
            app.menus
                .scrollbar
                .next_deadline_ms(1_500.0, app.typed_config.timing.framerate)
                .is_none(),
            "idle open menu schedules no scrollbar frames"
        );
        assert_ne!(
            render_menu_frame(app, 2.0),
            transition_frame,
            "wheel scroll changes the painted rows and thumb"
        );
        menu_leave(app, 1_500);
        app.tick(1_660);
        assert!(app.menus.scrollbar.factor() <= 0.001);
    }
}

#[test]
fn dock_menu_scrollbar_never_intercepts_item_clicks_and_closed_menu_stays_idle() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut app = app("menu-scrollbar-hit");
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("settings model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let mut target = None;
    for (index, binding) in model.bindings.iter().enumerate().take(3) {
        if binding.body.is_some() || binding.trailing.is_some() {
            target = Some(index);
            break;
        }
    }
    let index = target.expect("clickable row near the top");
    let (_row_x, y) = menu_row_point(&app, index);
    let click_x = panel.right() - 11.0;
    menu_motion(&mut app, click_x, y, 1_000);
    app.tick(1_200);
    assert!(app.menus.scrollbar.factor() >= 0.999);
    let state = crate::menu::menu_scroll_state(&model.rows, panel, app.menus.scroll);
    let layout = app
        .menus
        .scrollbar
        .layout(panel, &state)
        .expect("overflow scrollbar visible");
    assert_eq!(
        layout.thumb.width,
        tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH
    );
    assert!(
        click_x < layout.thumb.x,
        "row click stays beside the thin scrollbar strip"
    );
    let thumb_mid = tinshell_draw::Point::new(
        layout.thumb.x + layout.thumb.width / 2.0,
        layout.thumb.y + layout.thumb.height / 2.0,
    );
    assert!(
        app.menus
            .scrollbar
            .hit_test(panel, &state, thumb_mid)
            .is_none()
    );
    menu_press(&mut app, click_x, y, 1_220);
    assert_eq!(app.menus.hovered_row, Some(index));
    assert!(
        app.menus.edit.is_some(),
        "row click beside the visual scrollbar still reaches the item"
    );
    app.menus.close();
    app.refresh_live_samples();
    let closed_fp = app.menu_fingerprint;
    assert_eq!(closed_fp, crate::app::MENU_CLOSED_FINGERPRINT);
    assert!(!app.menus.scrollbar.is_animating());
    assert_eq!(app.menus.scrollbar.factor(), 0.0);
    assert!(!app.menu_scrollbar_enabled());
    app.tick(1_400);
    app.tick(1_416);
    assert_eq!(app.menu_fingerprint, closed_fp);
    assert_eq!(app.menus.scrollbar.factor(), 0.0);
}

#[test]
fn dock_menu_touchpad_flick_glides_and_wheel_stays_stepwise() {
    let mut app = long_wifi_menu_app("menu-flick-scroll");
    app.backend_poll_deadlines
        .insert("wifiMenu".to_string(), u64::MAX / 2);
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("menu model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let clip_top = panel.y + crate::menu::MENU_PAD;
    let x = panel.x + crate::menu::MENU_PAD + 40.0;
    let y = clip_top + 20.0;
    let max_scroll = {
        let state = crate::menu::menu_scroll_state(&model.rows, panel, 0.0);
        state.max_offset()
    };
    assert!(max_scroll >= 100.0, "long menu max scroll {max_scroll}");
    let scroll_event = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
        window: WindowId(9),
        kind: PointerKind::ScrollAxis {
            dx: 0.0,
            dy,
            source: tinshell_app::AxisSource::Finger,
            stop,
            timestamp_ms,
        },
        source: RuntimeInputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    app.handle_window_event(&scroll_event(40.0, false, 1_000), 1_000);
    app.handle_window_event(&scroll_event(40.0, false, 1_016), 1_016);
    let immediate = app.menus.scroll;
    assert!(
        immediate >= 79.0,
        "touchpad samples scroll immediately: {immediate}"
    );
    let before_coast_fp = app.menu_fingerprint;
    app.handle_window_event(&scroll_event(0.0, true, 1_032), 1_032);
    assert!(app.menus.flick.is_coasting());
    let flick_deadline = app
        .menus
        .flick
        .next_deadline_ms(1_032.0, app.typed_config.timing.framerate)
        .expect("flick deadline");
    let host_deadline = app.next_deadline_ms().expect("host flick deadline");
    assert!(host_deadline <= flick_deadline.ceil() as u64);
    app.tick(flick_deadline.ceil() as u64);
    let glided = app.menus.scroll;
    assert!(glided > immediate, "flick glides {glided} from {immediate}");
    assert!(glided <= max_scroll);
    assert_ne!(app.menu_fingerprint, before_coast_fp);
    for _ in 0..60 {
        let Some(next) = app
            .menus
            .flick
            .next_deadline_ms(app.host_now_ms as f64, app.typed_config.timing.framerate)
        else {
            break;
        };
        app.tick(next.ceil() as u64);
        assert!(app.menus.scroll <= max_scroll);
    }
    assert!(!app.menus.flick.is_active());

    app.menus.scroll = 0.0;
    app.refresh_live_samples();
    app.handle_window_event(&scroll_event(40.0, false, 1_500), 1_500);
    app.handle_window_event(&scroll_event(40.0, false, 1_516), 1_516);
    app.handle_window_event(&scroll_event(0.0, true, 1_532), 1_532);
    app.tick(1_548);
    let gliding = app.menus.scroll;
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(9),
            kind: PointerKind::Axis { dx: 0.0, dy: 15.0 },
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        1_548,
    );
    let stepped = app.menus.scroll;
    assert!(
        (stepped - (gliding + 15.0).min(max_scroll)).abs() < 1e-6,
        "wheel stays discrete: {gliding} -> {stepped}"
    );
    app.tick(1_564);
    assert!(app.menus.scroll == stepped, "wheel cancels flick glide");

    app.menus.scroll = 0.0;
    app.refresh_live_samples();
    app.handle_window_event(&scroll_event(40.0, false, 1_800), 1_800);
    app.handle_window_event(&scroll_event(40.0, false, 1_816), 1_816);
    app.handle_window_event(&scroll_event(0.0, true, 1_832), 1_832);
    let margin_x = panel.x + 1.0;
    let margin_y = panel.y + 1.0;
    menu_press(&mut app, margin_x, margin_y, 1_832);
    assert!(!app.menus.flick.is_active() && !app.menus.flick.is_coasting());
    let held = app.menus.scroll;
    app.tick(1_848);
    assert!(app.menus.scroll == held, "press cancels flick glide");

    app.handle_window_event(&scroll_event(40.0, false, 1_900), 1_900);
    app.handle_window_event(&scroll_event(40.0, false, 1_916), 1_916);
    app.handle_window_event(&scroll_event(0.0, true, 1_932), 1_932);
    menu_leave(&mut app, 1_932);
    assert!(!app.menus.flick.is_active() && !app.menus.flick.is_coasting());
    let left = app.menus.scroll;
    app.tick(1_948);
    assert!(app.menus.scroll == left, "leave cancels flick glide");

    app.menus.scroll = 0.0;
    app.refresh_live_samples();
    app.handle_window_event(&scroll_event(200.0, false, 2_000), 2_000);
    app.handle_window_event(&scroll_event(0.0, true, 2_016), 2_016);
    assert!(app.menus.scroll == max_scroll);
    app.tick(2_032);
    assert!(app.menus.scroll == max_scroll);
    assert!(
        app.menus
            .flick
            .next_deadline_ms(2_032.0, app.typed_config.timing.framerate)
            .is_none(),
        "clamping stops the flick deadline"
    );
}

#[test]
fn dock_menu_fractional_drag_tracks_raw_deltas_and_coasts_monotonically() {
    let mut app = long_wifi_menu_app("menu-flick-timeline");
    app.backend_poll_deadlines
        .insert("wifiMenu".to_string(), u64::MAX / 2);
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("menu model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let clip_top = panel.y + crate::menu::MENU_PAD;
    let x = panel.x + crate::menu::MENU_PAD + 40.0;
    let y = clip_top + 20.0;
    let max_scroll = crate::menu::menu_scroll_state(&model.rows, panel, 0.0).max_offset();
    assert!(max_scroll > 100.0);
    let scroll_event = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
        window: WindowId(9),
        kind: PointerKind::ScrollAxis {
            dx: 0.0,
            dy,
            source: tinshell_app::AxisSource::Finger,
            stop,
            timestamp_ms,
        },
        source: RuntimeInputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    let frame_delta = 3.25;
    let mut raw = 0.0;
    let mut timestamp = 1_000u64;
    for _ in 0..10 {
        app.handle_window_event(&scroll_event(frame_delta, false, timestamp), timestamp);
        raw += frame_delta;
        assert!(
            (app.menus.scroll - raw).abs() < 1e-9,
            "menu drag {} != raw {raw}",
            app.menus.scroll
        );
        timestamp += 16;
    }
    let release = timestamp + 8;
    app.handle_window_event(&scroll_event(0.0, true, release), release);
    let at_lift = app.menus.scroll;
    assert!((at_lift - raw).abs() < 1e-9, "stop frame moved menu");
    let mut steps = Vec::new();
    let mut now = release;
    let mut previous = at_lift;
    while let Some(deadline) = app
        .menus
        .flick
        .next_deadline_ms(now as f64, app.typed_config.timing.framerate)
    {
        if steps.len() > 300 {
            break;
        }
        now = deadline.ceil().max(now as f64) as u64;
        app.tick(now);
        let offset = app.menus.scroll;
        steps.push(offset - previous);
        previous = offset;
    }
    assert!(steps.len() > 4, "menu coast too fast: {steps:?}");
    let per_frame = (frame_delta / 16.0) * (1000.0 / 60.0);
    assert!(steps[0] > 0.0 && steps[0] <= per_frame + 1e-6);
    for pair in steps.windows(2) {
        assert!(
            pair[1] <= pair[0] + 1e-9,
            "dock menu coast accelerated: {pair:?}"
        );
    }
    assert!(!app.menus.flick.is_active());
}

#[test]
fn password_eye_hover_tracks_only_direct_pointer_overlap() {
    let mut app = long_wifi_menu_app("menu-eye-hover");
    app.models.wifi.password_for = Some("Cafe0".into());
    app.models.wifi.password_buffer.set_text("");
    app.models.wifi.password_visible = false;
    app.sync_open_menu_panel();
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("menu model");
    let index = model
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
        .expect("password row");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_width = app.menu_row_width(model.rows.len(), panel);
    let row_rect = tinshell_draw::Rect::new(
        panel.x + crate::menu::MENU_PAD,
        panel.y + crate::menu::MENU_PAD + index as f64 * crate::menu::ROW_HEIGHT - app.menus.scroll,
        row_width,
        crate::menu::ROW_HEIGHT,
    );
    let eye = crate::menu::password_eye_rect(row_rect, &app.typed_config);
    let body = (
        row_rect.x + 40.0,
        row_rect.y + crate::menu::ROW_HEIGHT / 2.0,
    );
    let eye_point = (eye.x + eye.width / 2.0, eye.y + eye.height / 2.0);

    menu_motion(&mut app, body.0, body.1, 1_000);
    assert_eq!(app.menus.hovered_row, Some(index));
    assert_eq!(app.menus.hovered_eye_row, None);
    let body_frame = render_menu_frame(&mut app, 2.0);
    let body_fp = app.menu_fingerprint;
    let body_eye_hover = app.live_menu_model().unwrap().rows.iter().any(|row| {
        matches!(
            row.kind,
            crate::menu::RowKind::PasswordEntry {
                eye_hovered: true,
                ..
            }
        )
    });
    assert!(!body_eye_hover);

    menu_motion(&mut app, eye_point.0, eye_point.1, 1_020);
    assert_eq!(app.menus.hovered_row, Some(index));
    assert_eq!(app.menus.hovered_eye_row, Some(index));
    assert_ne!(app.menu_fingerprint, body_fp);
    let eye_frame = render_menu_frame(&mut app, 2.0);
    assert_ne!(eye_frame, body_frame, "eye hover changes eye paint only");
    let eye_eye_hover = app.live_menu_model().unwrap().rows.iter().any(|row| {
        matches!(
            row.kind,
            crate::menu::RowKind::PasswordEntry {
                eye_hovered: true,
                ..
            }
        )
    });
    assert!(eye_eye_hover);

    menu_motion(&mut app, body.0, body.1, 1_040);
    assert_eq!(app.menus.hovered_eye_row, None);
    assert_eq!(
        render_menu_frame(&mut app, 2.0),
        body_frame,
        "row hover leaves the eye glyph at rest"
    );
    menu_leave(&mut app, 1_060);
    assert_eq!(app.menus.hovered_eye_row, None);
}

#[test]
fn menu_inline_entry_clicks_place_caret_and_drag_selects() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut app = app("menu-entry-caret");
    app.backend = fake_menu_backend(&calls);
    app.typed_config.screengrab.dir = "abcdef".to_string();
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    app.register_window(WindowId(9), DockWindowRole::Menu);
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("settings model");
    let row = model
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::Entry { .. }))
        .expect("inline entry row");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
    let label = match &model.rows[row].kind {
        crate::menu::RowKind::Entry { label, .. } => label.clone(),
        _ => unreachable!(),
    };
    let (_surface, cr) = tinshell_draw::Canvas::new_surface(8, 8).unwrap();
    let canvas = tinshell_draw::Canvas::new(&cr);
    let y = row_rect.y + row_rect.height / 2.0;
    let x2 = crate::menu::inline_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        &label,
        "abcdef",
        None,
        2,
    );
    menu_press(&mut app, x2, y, 1_000);
    let edit = app.menus.edit.as_ref().expect("inline edit started");
    assert_eq!(edit.field, crate::menu::ScreengrabField::Dir);
    assert_eq!(edit.buffer.cursor(), 2);
    assert_eq!(
        app.menus.text_drag,
        Some(crate::menu::MenuTextDrag {
            target: crate::menu::MenuTextTarget::Entry(crate::menu::ScreengrabField::Dir),
            row,
        })
    );

    let x5 = crate::menu::inline_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        &label,
        "abcdef",
        Some(2),
        5,
    );
    menu_motion(&mut app, x5, y, 1_010);
    let edit = app.menus.edit.as_ref().expect("inline edit");
    assert_eq!(edit.buffer.selection(), Some((2, 5)));
    menu_release(&mut app, x5, y, 1_020);
    assert!(app.menus.text_drag.is_none());
    assert_eq!(
        app.menus.edit.as_ref().unwrap().buffer.selection(),
        Some((2, 5))
    );

    let field = crate::menu::inline_entry_field_rect(&canvas, &app.typed_config, row_rect, &label);
    menu_press(&mut app, field.x + field.width + 8.0, y, 1_030);
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.cursor(), 6);
    menu_release(&mut app, field.x + field.width + 8.0, y, 1_040);
    menu_press(&mut app, field.x - 4.0, y, 1_050);
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.cursor(), 0);
    menu_release(&mut app, field.x - 4.0, y, 1_060);

    let long = "a".repeat(160);
    app.typed_config.screengrab.dir = long.clone();
    if let Some(edit) = app.menus.edit.as_mut() {
        edit.buffer.set_text(long.clone());
    }
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("settings model");
    let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
    let end = crate::menu::inline_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        &label,
        &long,
        Some(160),
        160,
    );
    menu_press(&mut app, end, y, 1_070);
    assert_eq!(app.menus.edit.as_ref().unwrap().buffer.cursor(), 160);
    menu_release(&mut app, end, y, 1_080);
}

#[test]
fn menu_password_entry_clicks_place_caret_drag_and_eye_still_toggles() {
    use tinshell_draw::Rect;
    let mut app = long_wifi_menu_app("menu-password-caret");
    app.models.wifi.password_for = Some("Cafe0".into());
    app.models.wifi.password_buffer.set_text("secret");
    app.models.wifi.password_visible = false;
    app.models.wifi.password_buffer.set_cursor(6);
    app.models.wifi.password_buffer.move_cursor_to(6, true);
    app.sync_open_menu_panel();
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("wifi model");
    let row = model
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
        .expect("password row");
    scroll_menu_to_row(&mut app, row);
    app.sync_open_menu_panel();
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("wifi model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
    let (_surface, cr) = tinshell_draw::Canvas::new_surface(8, 8).unwrap();
    let canvas = tinshell_draw::Canvas::new(&cr);
    let y = row_rect.y + row_rect.height / 2.0;
    let field = crate::menu::password_entry_field_rect(row_rect, &app.typed_config);
    let x2 = crate::menu::password_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        "secret",
        false,
        Some(6),
        2,
    );
    menu_press(&mut app, x2, y, 1_000);
    assert_eq!(app.models.wifi.password_buffer.cursor(), 2);
    assert_eq!(
        app.menus.text_drag,
        Some(crate::menu::MenuTextDrag {
            target: crate::menu::MenuTextTarget::Password,
            row,
        })
    );
    let x5 = crate::menu::password_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        "secret",
        false,
        Some(2),
        5,
    );
    menu_motion(&mut app, x5, y, 1_010);
    assert_eq!(app.models.wifi.password_buffer.selection(), Some((2, 5)));
    menu_release(&mut app, x5, y, 1_020);
    assert!(app.menus.text_drag.is_none());
    assert_eq!(app.models.wifi.password_buffer.selection(), Some((2, 5)));

    menu_press(&mut app, field.x + field.width + 8.0, y, 1_030);
    assert_eq!(app.models.wifi.password_buffer.cursor(), 6);
    menu_release(&mut app, field.x + field.width + 8.0, y, 1_040);
    menu_press(&mut app, field.x - 4.0, y, 1_050);
    assert_eq!(app.models.wifi.password_buffer.cursor(), 0);
    menu_release(&mut app, field.x - 4.0, y, 1_060);

    let eye = crate::menu::password_eye_rect(row_rect, &app.typed_config);
    let eye_point = (eye.x + eye.width / 2.0, eye.y + eye.height / 2.0);
    let previous_cursor = app.models.wifi.password_buffer.cursor();
    menu_press(&mut app, eye_point.0, eye_point.1, 1_070);
    assert!(app.models.wifi.password_visible);
    assert!(app.menus.text_drag.is_none());
    assert_eq!(app.models.wifi.password_buffer.cursor(), previous_cursor);
    menu_release(&mut app, eye_point.0, eye_point.1, 1_080);
    let model = app.live_menu_model().expect("wifi model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_rect: Rect = app.menu_row_rect(model.rows.len(), panel, row);
    let x4 = crate::menu::password_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        "secret",
        true,
        Some(0),
        4,
    );
    menu_press(&mut app, x4, y, 1_090);
    assert_eq!(app.models.wifi.password_buffer.cursor(), 4);
    menu_release(&mut app, x4, y, 1_100);

    let long = "z".repeat(160);
    app.models.wifi.password_buffer.set_text(long.clone());
    app.models.wifi.password_visible = false;
    app.refresh_live_samples();
    let model = app.live_menu_model().expect("wifi model");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_rect = app.menu_row_rect(model.rows.len(), panel, row);
    let end = crate::menu::password_entry_char_x(
        &canvas,
        &app.typed_config,
        row_rect,
        &long,
        false,
        Some(160),
        160,
    );
    let click_x = end.min(row_rect.x + row_rect.width - crate::menu::ROW_R - 40.0);
    menu_press(&mut app, click_x, y, 1_110);
    assert!(app.models.wifi.password_buffer.cursor() > 0);
    menu_release(&mut app, click_x, y, 1_120);
}

#[test]
fn opening_and_closing_menu_changes_only_menu_fingerprint() {
    let mut app = app("menu-only");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("top-right");
    app.sync_model_visibility();
    for _ in 0..64 {
        app.tick(100);
    }
    let closed = app.scene_window_fingerprints();
    app.menus.open = Some(MenuKind::Wifi);
    app.refresh_live_samples();
    let open = app.scene_window_fingerprints();
    assert_eq!(open[0], closed[0]);
    assert_ne!(open[1].1, closed[1].1);
    assert_eq!(open[2], closed[2]);
    app.close_menu(100);
    app.menus.tick(100.0 + app.typed_config.timing.menu_fade);
    app.refresh_live_samples();
    let closed_again = app.scene_window_fingerprints();
    assert_eq!(closed_again, closed);
}

#[test]
fn menu_fade_in_and_out_follow_configured_timing() {
    let mut app = app("menu-fade-timeline");
    app.backend = tinshell_applets::Backend::empty();
    let duration = app.typed_config.timing.menu_fade;
    assert_eq!(duration, 180.0);
    let opened = app.menus.toggle_at(
        MenuKind::ScreengrabSettings,
        &app.typed_config,
        1,
        320.0,
        1_000.0,
    );
    assert!(opened);
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
    assert_eq!(app.menus.closing, None);
    assert!(app.menus.panel_rect.is_some());
    assert_eq!(app.menus.opacity(1_000.0), 0.0);
    let mid = 1_000.0 + duration / 2.0;
    assert!((app.menus.opacity(mid) - crate::fade::ease_out_cubic(0.5)).abs() < 1e-12);
    let end = 1_000.0 + duration;
    assert_eq!(app.menus.opacity(end), 1.0);
    assert!(!app.menus.is_fading(end));

    app.menus.scroll = 32.0;
    app.close_menu(end as u64);
    assert_eq!(app.menus.open, None);
    assert_eq!(app.menus.closing, Some(MenuKind::ScreengrabSettings));
    assert_eq!(app.menus.opacity(end), 1.0);
    assert_eq!(app.menus.scroll, 32.0);
    let close_mid = end + duration / 2.0;
    assert!(
        (app.menus.opacity(close_mid) - (1.0 - crate::fade::ease_out_cubic(0.5))).abs() < 1e-12
    );
    assert_eq!(app.menus.opacity(end + duration), 0.0);
    assert!(app.menus.panel_rect.is_some());
    app.tick((end + duration) as u64);
    assert_eq!(app.menus.active_kind(), None);
    assert_eq!(app.menus.closing, None);
    assert_eq!(app.menus.panel_rect, None);
    assert_eq!(app.menus.scroll, 0.0);
    assert_eq!(app.menus.opacity(end + duration), 0.0);
    assert!(!app.menus.is_fading(end + duration));
}

#[test]
fn menu_fade_reopen_and_switch_keep_current_opacity() {
    let mut app = app("menu-fade-reopen");
    app.backend = tinshell_applets::Backend::empty();
    let duration = app.typed_config.timing.menu_fade;
    let open_at = 1_000.0;
    assert!(app.menus.toggle_at(
        MenuKind::ScreengrabSettings,
        &app.typed_config,
        1,
        320.0,
        open_at,
    ));
    let mid = open_at + duration / 2.0;
    let before_close = app.menus.opacity(mid);
    assert!((before_close - crate::fade::ease_out_cubic(0.5)).abs() < 1e-12);
    app.close_menu(mid as u64);
    assert_eq!(app.menus.closing, Some(MenuKind::ScreengrabSettings));

    let close_mid = mid + duration / 2.0;
    let before_reopen = app.menus.opacity(close_mid);
    assert!((before_reopen - before_close * 0.125).abs() < 1e-12);
    assert!(app.menus.toggle_at(
        MenuKind::ScreengrabSettings,
        &app.typed_config,
        1,
        320.0,
        close_mid,
    ));
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
    assert_eq!(app.menus.closing, None);
    assert_eq!(
        app.menus.opacity(close_mid),
        before_reopen,
        "reopen must not snap opacity to zero"
    );
    let reopen_mid = close_mid + duration / 2.0;
    let expected = before_reopen + (1.0 - before_reopen) * crate::fade::ease_out_cubic(0.5);
    assert!((app.menus.opacity(reopen_mid) - expected).abs() < 1e-12);
    assert_eq!(app.menus.opacity(close_mid + duration), 1.0);

    let close_at = close_mid + duration;
    app.close_menu(close_at as u64);
    let switch_mid = close_at + duration / 2.0;
    let before_switch = app.menus.opacity(switch_mid);
    assert!((before_switch - 0.125).abs() < 1e-12);
    assert!(app.menus.toggle_at(
        MenuKind::Bluetooth,
        &app.typed_config,
        1,
        app.typed_config.appearance.menu.width,
        switch_mid,
    ));
    assert_eq!(app.menus.open, Some(MenuKind::Bluetooth));
    assert_eq!(app.menus.closing, None);
    assert_eq!(app.menus.opacity(switch_mid), before_switch);
    let switched_mid = switch_mid + duration / 2.0;
    let switched_expected =
        before_switch + (1.0 - before_switch) * crate::fade::ease_out_cubic(0.5);
    assert!((app.menus.opacity(switched_mid) - switched_expected).abs() < 1e-12);
    assert_eq!(app.menus.opacity(switch_mid + duration), 1.0);

    let settled_at = switch_mid + duration;
    assert!(app.menus.toggle_at(
        MenuKind::ScreengrabSettings,
        &app.typed_config,
        1,
        320.0,
        settled_at,
    ));
    assert_eq!(app.menus.open, Some(MenuKind::ScreengrabSettings));
    assert_eq!(app.menus.opacity(settled_at), 1.0);
    assert!(!app.menus.is_fading(settled_at));
    assert!(
        app.menus
            .next_frame_ms(settled_at, app.typed_config.timing.framerate)
            .is_none()
    );
}

#[test]
fn menu_fade_schedules_frame_deadlines_and_settles_idle() {
    let mut app = app("menu-fade-deadlines");
    app.backend = tinshell_applets::Backend::empty();
    let duration = app.typed_config.timing.menu_fade;
    let start = 1_000u64;
    app.tick_with_clock(start, Some(DialTime::fixed(8, 0, 0)));
    assert!(app.menus.toggle_at(
        MenuKind::ScreengrabSettings,
        &app.typed_config,
        1,
        320.0,
        start as f64,
    ));
    let first = app.next_deadline_ms().expect("open fade deadline");
    assert!(first > start && first <= start + 17, "unexpected {first}");
    let open_end = start + duration as u64;
    let mut now = start;
    let mut frames = 0usize;
    while now < open_end {
        let next = app.next_deadline_ms().expect("open fade frame deadline");
        assert!(
            next > now,
            "open deadline {next} did not advance past {now}"
        );
        now = next.min(open_end);
        app.tick(now);
        frames += 1;
    }
    assert!(frames >= 8, "expected frame-paced open fade, got {frames}");
    assert_eq!(app.menus.opacity(open_end as f64), 1.0);
    assert!(!app.menus.is_fading(open_end as f64));
    assert!(
        app.menus
            .next_frame_ms(open_end as f64, app.typed_config.timing.framerate)
            .is_none()
    );

    app.close_menu(open_end);
    let first_close = app.next_deadline_ms().expect("close fade deadline");
    assert!(
        first_close > open_end && first_close <= open_end + 17,
        "unexpected {first_close}"
    );
    let close_end = open_end + duration as u64;
    let mut now = open_end;
    let mut close_frames = 0usize;
    while now < close_end {
        let next = app.next_deadline_ms().expect("close fade frame deadline");
        assert!(
            next > now,
            "close deadline {next} did not advance past {now}"
        );
        now = next.min(close_end);
        app.tick(now);
        close_frames += 1;
    }
    assert!(
        close_frames >= 8,
        "expected frame-paced close fade, got {close_frames}"
    );
    assert_eq!(app.menus.active_kind(), None);
    assert_eq!(app.menus.closing, None);
    assert!(!app.menus.is_fading(close_end as f64));
    assert!(
        app.menus
            .next_frame_ms(close_end as f64, app.typed_config.timing.framerate)
            .is_none()
    );
    assert!(
        app.next_deadline_ms()
            .is_none_or(|deadline| deadline > close_end),
        "menu fade must leave no running deadline"
    );
}

#[test]
fn menu_fade_input_region_and_pointer_clicks_follow_open_and_close() {
    let mut app = app("menu-fade-input");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.register_window(WindowId(9), DockWindowRole::Menu);
    app.tick(0);
    assert!(app.menus.toggle_at(
        MenuKind::ScreengrabSettings,
        &app.typed_config,
        1,
        320.0,
        0.0,
    ));
    app.sync_open_menu_panel();
    let panel = app.menus.panel_rect.expect("open menu panel");
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    let region = bindings[1].input_region.as_ref().unwrap();
    assert!(
        region.contains(panel.x.round() as i32 + 1, panel.y.round() as i32 + 1),
        "open fade menu keeps its panel input region"
    );
    let save_folder = app
        .live_menu_model()
        .unwrap()
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::Entry { .. }))
        .expect("save folder entry row");
    let option = save_folder + 1;
    let (x, y) = menu_row_point(&app, save_folder);
    menu_motion(&mut app, x, y, 90);
    assert_eq!(app.menus.hovered_row, Some(save_folder));
    menu_press(&mut app, x, y, 90);
    assert!(
        app.menus.edit.is_some(),
        "open fade menu accepts pointer clicks"
    );
    let (option_x, option_y) = menu_row_point(&app, option);
    app.menus.edit = None;

    app.close_menu(90);
    assert_eq!(app.menus.open, None);
    assert_eq!(app.menus.closing, Some(MenuKind::ScreengrabSettings));
    assert!(app.menus.opacity(90.0) > 0.0);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert!(
        bindings[1]
            .input_region
            .as_ref()
            .is_some_and(InputRegion::is_empty),
        "closing ghost clears the menu input region"
    );
    let hovered = app.menus.hovered_row;
    menu_press(&mut app, x, y, 100);
    assert!(
        app.menus.edit.is_none(),
        "closing fade menu ignores pointer clicks"
    );
    menu_motion(&mut app, option_x, option_y, 100);
    assert_eq!(
        app.menus.hovered_row, hovered,
        "closing fade menu ignores pointer hover"
    );
    app.tick(90 + app.typed_config.timing.menu_fade as u64);
    assert_eq!(app.menus.active_kind(), None);
    let bindings = <DockApp as WindowApplication>::window_bindings(&app);
    assert!(
        bindings[1]
            .input_region
            .as_ref()
            .is_some_and(InputRegion::is_empty)
    );
}

#[test]
fn all_menu_kinds_render_fade_opacity_and_settle_blank() {
    for kind in [
        MenuKind::Wifi,
        MenuKind::Bluetooth,
        MenuKind::ScreengrabCapture,
        MenuKind::ScreengrabSettings,
    ] {
        let mut app = app(&format!("menu-fade-render-{}", kind.label()));
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.backend = fake_menu_backend(&calls);
        let duration = app.typed_config.timing.menu_fade;
        app.tick(1_000);
        let natural = if kind == MenuKind::ScreengrabCapture {
            142.0
        } else if kind == MenuKind::ScreengrabSettings {
            320.0
        } else {
            app.typed_config.appearance.menu.width
        };
        assert!(
            app.menus
                .toggle_at(kind, &app.typed_config, 1, natural, 1_000.0,)
        );
        app.sync_open_menu_panel();
        let (width, height) = if kind == MenuKind::ScreengrabCapture {
            (142u32, 40u32)
        } else {
            menu_extent(&app)
        };
        let render_alpha = |app: &mut DockApp| {
            let mut surface = app
                .render_window("menu", width.max(1), height.max(1), 1.0)
                .unwrap();
            rendered_alpha_sum(&mut surface)
        };
        assert_eq!(
            render_alpha(&mut app),
            0,
            "{kind:?} paints nothing at fade start"
        );
        app.tick(1_000 + (duration / 2.0) as u64);
        let mid = render_alpha(&mut app);
        assert!(mid > 0, "{kind:?} paints during fade-in");
        app.tick(1_000 + duration as u64);
        let full = render_alpha(&mut app);
        assert!(full > mid, "{kind:?} reaches full opacity");

        app.close_menu(1_000 + duration as u64);
        assert_eq!(app.menus.open, None);
        app.tick(1_000 + duration as u64 + (duration / 2.0) as u64);
        let closing = render_alpha(&mut app);
        assert!(
            closing > 0 && closing < full,
            "{kind:?} fades out while visible"
        );
        app.tick(1_000 + (2.0 * duration) as u64);
        assert_eq!(app.menus.active_kind(), None);
        assert_eq!(
            render_alpha(&mut app),
            0,
            "{kind:?} settles to blank after close fade"
        );
    }
}

fn assert_pill_frame_opaque(app: &mut DockApp, label: &str) -> (u32, u32) {
    let spec = app.layer_specs()[0].clone();
    let (width, height) = spec.wire_size();
    let mut surface = app.render_window("pill", width, height, 1.0).unwrap();
    assert_eq!(
        (surface.width() as u32, surface.height() as u32),
        (width, height),
        "{label}: frame size must match the layer spec"
    );
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    let mut painted = 0u64;
    let mut max_alpha = 0u8;
    for y in 0..height as usize {
        for x in 0..width as usize {
            let alpha = data[y * stride + x * 4 + 3];
            max_alpha = max_alpha.max(alpha);
            if alpha > 0 {
                painted += 1;
            }
        }
    }
    let band = app.router.band_len.max(app.typed_config.layout.icon_size);
    assert!(max_alpha >= 200, "{label}: blank dock frame");
    assert!(
        painted as f64 >= band * 2.0,
        "{label}: painted={painted} max_alpha={max_alpha} band={band}"
    );
    (width, height)
}

#[test]
fn panel_open_and_close_frames_stay_opaque_with_keyboard_toggled_in_place() {
    let mut app = volume_app("panel-frames");
    set_volume(&mut app, 72.0, false, SpeakerKind::Speaker, 1_000.0);
    app.tick(1_000);
    let resting_spec = app.layer_specs()[0].clone();
    assert_eq!(
        resting_spec.keyboard,
        tinshell_window::KeyboardInteractivity::None
    );

    pointer_enter(&mut app, "volume", 1_000);
    assert_eq!(app.panel_hub.current(), Some("volume"));
    assert_eq!(
        app.layer_specs()[0].keyboard,
        tinshell_window::KeyboardInteractivity::OnDemand
    );
    let mut seen_on_demand = false;
    let mut seen_none_back = false;
    let mut t = 1_000u64;
    for _ in 0..25 {
        t += 16;
        app.tick(t);
        assert_pill_frame_opaque(&mut app, "opening");
        let spec = app.layer_specs()[0].clone();
        assert_eq!(spec.wire_size(), resting_spec.wire_size());
        assert_eq!(spec.margins, resting_spec.margins);
        assert_eq!(
            spec.keyboard,
            tinshell_window::KeyboardInteractivity::OnDemand
        );
        seen_on_demand = true;
    }
    assert!(!app.live.panel.is_animating());

    let leave_ms = t + 100;
    pointer_leave(&mut app, leave_ms);
    for _ in 0..90 {
        t += 16;
        app.tick(t);
        assert_pill_frame_opaque(&mut app, "closing");
        let spec = app.layer_specs()[0].clone();
        if app.panel_hub.is_open() {
            assert_eq!(
                spec.keyboard,
                tinshell_window::KeyboardInteractivity::OnDemand
            );
            seen_on_demand = true;
        } else {
            assert_eq!(spec.keyboard, tinshell_window::KeyboardInteractivity::None);
            seen_none_back = true;
        }
        if seen_none_back {
            break;
        }
    }
    assert!(seen_on_demand && seen_none_back);
    assert!(app.panel_hub.current().is_none());
    assert_eq!(app.layer_specs()[0].wire_size(), resting_spec.wire_size());
    assert_eq!(app.layer_specs()[0].margins, resting_spec.margins);
}

#[test]
fn hide_to_show_from_open_overflow_panel_rehomes_with_crescent_occlusion() {
    let mut app = app("hide-show-reveal");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let icon = app.typed_config.layout.icon_size;

    app.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        1_000.0,
        true,
    );
    assert!(app.row.is_revealed());
    let reveal_duration = crate::row::overflow_eval_duration_ms(
        app.typed_config
            .timing
            .pill_anim
            .max(app.typed_config.timing.appear_anim),
    );
    let mut t = 1_000u64;
    for _ in 0..((reveal_duration / 16.0).ceil() as usize + 100) {
        t += 16;
        app.tick(t);
        if !app.row.is_revealing() {
            break;
        }
    }
    assert!(app.row.is_revealed());
    assert!(!app.row.is_revealing());

    // Live menu selection: Hide -> Show queues while the reveal session is open.
    app.run_step_action("overflow", 1, t);
    assert_eq!(app.state.overflow_mode(), "show");
    assert!(app.pending_overflow_transition.is_some());
    assert!(app.row.is_revealed());
    assert!(app.live.panel_open("overflow"));
    assert!(!app.live.is_closing("overflow"));
    assert!(!app.row.is_overflow_transitioning());
    assert!(!app.row.blocks_interaction());
    let hide_slot_waiting = app.row.entry("overflow").unwrap().slot;

    let check_frame = |app: &mut DockApp, label: &str| {
        let spec = app.layer_specs()[0].clone();
        let (width, height) = spec.wire_size();
        let surface = app.render_window("pill", width, height, 1.0).unwrap();
        assert_eq!(
            (surface.width() as u32, surface.height() as u32),
            (width, height),
            "{label}: layer size mismatch"
        );
        assert_eq!(
            width as f64,
            app.router.band_len.max(icon).round(),
            "{label}: layer width differs from band"
        );
        let mut boxes: Vec<(String, f64, bool)> = app
            .row
            .entries()
            .iter()
            .filter(|entry| !entry.hidden)
            .map(|entry| {
                (
                    entry.name.clone(),
                    entry.slot - app.router.band_start,
                    entry.suppressed,
                )
            })
            .collect();
        boxes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        for (name, x, _) in &boxes {
            assert!(*x >= -0.5, "{label}: {name} clips left at {x}");
            assert!(
                *x + icon <= f64::from(width) + 0.5,
                "{label}: {name} clips right at {x} of {width}"
            );
        }
        let occluder = app.row.transition_occluder_slot();
        if let Some(slot) = occluder {
            let overflow = app.row.entry("overflow").expect("overflow entry");
            assert_eq!(
                slot, overflow.slot,
                "{label}: occluder follows overflow disc"
            );
        }
        let opaque: Vec<&(String, f64, bool)> = boxes.iter().filter(|item| !item.2).collect();
        for pair in opaque.windows(2) {
            if pair[1].1 < pair[0].1 + icon - 0.5 {
                let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                assert!(
                    !overflow_pair || occluder.is_some(),
                    "{label}: {} at {} overlaps overflow {} at {} without crescent occlusion",
                    pair[0].0,
                    pair[0].1,
                    pair[1].0,
                    pair[1].1
                );
            }
        }
    };
    check_frame(&mut app, "hide-show-waiting");
    // The user closes the overflow applet through the normal Escape path.
    assert!(
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.live.is_closing("overflow") || !app.live.panel_open("overflow"),
        "normal user Escape closes the overflow panel"
    );
    assert_eq!(
        app.row.entry("overflow").unwrap().slot,
        hide_slot_waiting,
        "overflow waits for the user close path before moving"
    );

    let mut frames = 0;
    let mut saw_transition = false;
    let max_frames = (app.typed_config.timing.pill_anim
        * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR
        * 3.0
        / 1000.0
        * app.typed_config.timing.framerate)
        .ceil() as usize
        + 400;
    loop {
        frames += 1;
        assert!(frames < max_frames, "hide->show transition did not settle");
        let deadline = app.next_deadline_ms().unwrap_or(t + 16);
        t = deadline.max(t + 16);
        app.tick(t);
        check_frame(&mut app, &format!("hide-show t={t}"));
        if app.row.is_overflow_transitioning() {
            saw_transition = true;
            assert!(app.row.blocks_interaction());
            assert!(
                !app.live.panel_open("overflow")
                    && !app.live.is_closing("overflow")
                    && !app.row.is_overflow_panel_open(),
                "motion starts only after the overflow closes"
            );
        } else if !saw_transition {
            assert!(!app.row.blocks_interaction(), "waiting stays interactive");
            assert!(app.row.transition_pill_span().is_none());
        }
        if !app.row.is_animating()
            && !app.row.is_revealing()
            && !app.row.has_collapse_deadline()
            && !app.live.panel_open("overflow")
            && !app.live.is_closing("overflow")
            && app.pending_overflow_transition.is_none()
            && app.row.mode() == OverflowMode::Show
        {
            break;
        }
    }
    assert!(
        saw_transition,
        "transition started after the user closed overflow"
    );
    // Wait past the old overflowIdle window: no stale reveal may remain.
    t += app.typed_config.timing.overflow_idle.ceil() as u64 + 1;
    app.tick(t);
    check_frame(&mut app, "hide-show-after-idle");
    let offsets = app
        .row
        .compute_offsets_for(app.row.geometry(), app.row.is_revealed());
    let hidden = app.row.hidden_names();
    for entry in app.row.entries() {
        assert!(
            (entry.slot - offsets[&entry.name]).abs() < 0.5,
            "after settle {} at {} expected {}",
            entry.name,
            entry.slot,
            offsets[&entry.name]
        );
        if entry.name != "overflow" && hidden.contains(&entry.name) {
            assert!(entry.hidden, "{} parks in Show", entry.name);
        } else {
            assert!(!entry.hidden, "{} stays visible in Show", entry.name);
        }
    }
}

#[test]
fn hide_to_show_waiting_queues_until_user_close_then_blocks_input() {
    let mut app = app("hide-show-block");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.register_window(WindowId(2), DockWindowRole::Menu);
    app.register_window(WindowId(3), DockWindowRole::Corner);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let icon = app.typed_config.layout.icon_size;
    let hide_slot = app.row.entry("overflow").unwrap().slot;
    assert_eq!(app.state.overflow_mode(), "hide");

    app.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        1_000.0,
        true,
    );
    let mut t = 1_000u64;
    let reveal_limit = t
        + crate::row::overflow_eval_duration_ms(
            app.typed_config
                .timing
                .pill_anim
                .max(app.typed_config.timing.appear_anim),
        ) as u64
        + 5_000;
    while app.row.is_revealing() || app.live.panel.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        assert!(t < reveal_limit, "hide reveal did not settle");
    }
    assert!(app.row.is_revealed());
    assert!(app.live.panel_open("overflow"));

    app.run_step_action("overflow", 1, t);
    assert_eq!(
        app.state.overflow_mode(),
        "show",
        "show persists at request"
    );
    assert!(
        app.pending_overflow_transition.is_some(),
        "show request is queued"
    );
    assert!(
        !app.row.is_overflow_transitioning(),
        "no motion while waiting"
    );
    assert!(!app.row.blocks_interaction(), "waiting keeps input usable");
    assert!(app.row.is_revealed(), "reveal fan stays open");
    assert!(app.live.panel_open("overflow"), "overflow panel stays open");
    assert!(
        !app.live.is_closing("overflow"),
        "overflow panel is not force-closed"
    );
    assert!(
        !app.row.has_collapse_deadline(),
        "reveal fan is not forced collapsed"
    );
    assert_eq!(
        app.row.entry("overflow").unwrap().slot,
        hide_slot,
        "overflow does not move while waiting"
    );

    // Waiting state accepts the user's normal pointer close path.
    assert!(
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(3),
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x: 10.0,
                y: 10.0,
                modifiers: Default::default(),
                serial: None,
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.live.is_closing("overflow") || !app.live.panel_open("overflow"),
        "normal corner close starts closing the panel"
    );
    assert!(app.pending_overflow_transition.is_some());
    assert!(
        !app.row.blocks_interaction(),
        "panel close still before motion"
    );

    let mut saw_motion = false;
    let mut frames = 0;
    while !saw_motion {
        frames += 1;
        assert!(frames < 800, "waiting close did not settle into motion");
        let deadline = app.next_deadline_ms().unwrap_or(t + 16);
        t = deadline.max(t + 1);
        app.tick(t);
        if app.row.is_overflow_transitioning() {
            saw_motion = true;
            assert!(app.row.blocks_interaction(), "blocked when motion begins");
            assert!(app.pending_overflow_transition.is_none());
            assert_eq!(app.row.mode(), OverflowMode::Show);
            assert!(
                !app.live.panel_open("overflow")
                    && !app.live.is_closing("overflow")
                    && !app.row.is_overflow_panel_open()
                    && !app.row.is_revealed()
                    && !app.row.is_revealing(),
                "motion begins after overflow panel and reveal fan settle"
            );
        } else {
            assert!(!app.row.blocks_interaction(), "still waiting interactively");
            assert!(app.row.transition_pill_span().is_none());
            assert_overflow_frame_bounds(&mut app, &format!("hide-show waiting t={t}"));
        }
    }
    assert!(app.row.cursor_inside().is_empty());
    assert!(!app.clock.cursor_in_overflow);

    // Every input surface is ignored while motion is active.
    for (window, role) in [
        (WindowId(1), DockWindowRole::Pill),
        (WindowId(2), DockWindowRole::Menu),
        (WindowId(3), DockWindowRole::Corner),
    ] {
        let _ = role;
        let (x, y) = if window == WindowId(1) {
            applet_point(&app, "overflow")
        } else {
            (10.0, 10.0)
        };
        let events = app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
                source: RuntimeInputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            },
            t,
        );
        assert!(events.is_empty(), "pointer ignored on {role:?}");
    }
    assert!(
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x: 10.0,
                y: 10.0,
                modifiers: Default::default(),
                serial: None,
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Down,
                id: 1,
                x: 10.0,
                y: 10.0,
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            t,
        )
        .is_empty()
    );
    assert!(app.panel_hub.current().is_none());
    assert!(app.menus.open.is_none());

    let mut saw_growth = false;
    loop {
        let deadline = app.next_deadline_ms().unwrap_or(t + 16);
        t = deadline.max(t + 1);
        app.tick(t);
        assert_overflow_frame_bounds(&mut app, &format!("hide-show motion t={t}"));
        if app.row.transition_pill_span().is_some() {
            saw_growth = true;
        }
        if !app.row.is_animating() && !app.row.is_revealing() && !app.row.has_collapse_deadline() {
            break;
        }
        assert!(app.row.blocks_interaction(), "blocked through final flush");
    }
    assert!(saw_growth, "transition moved after close");
    assert!(!app.row.blocks_interaction(), "restored on final flush");
    assert!(app.pending_overflow_transition.is_none());
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert_eq!(app.row.transition_pill_span(), None);
    let final_overflow = app.row.entry("overflow").unwrap().slot;
    let nexts: Vec<f64> = app
        .row
        .entries()
        .iter()
        .filter(|entry| entry.name != "overflow" && !entry.hidden)
        .map(|entry| entry.slot)
        .collect();
    assert!(
        nexts
            .iter()
            .all(|slot| *slot + icon <= final_overflow + 0.5),
        "overflow takes the trailing slot after all shown applets"
    );

    // Wait past overflowIdle: no stale reveal or collapse deadline remains.
    t += app.typed_config.timing.overflow_idle.ceil() as u64 + 1;
    app.tick(t);
    assert!(!app.row.has_collapse_deadline());
    assert!(!app.row.is_revealed());
    assert_overflow_frame_bounds(&mut app, "hide-show after idle");

    // A fresh interaction is accepted only after completion.
    let (vx, vy) = applet_point(&app, "volume");
    let events = app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x: vx,
            y: vy,
            modifiers: Default::default(),
            serial: None,
        },
        t,
    );
    assert!(!events.is_empty(), "interaction restored after final flush");
    assert_eq!(app.panel_hub.current(), Some("volume"));
}

#[test]
fn overflow_mode_request_waits_for_panel_close_and_pointer_leave() {
    let t0 = 1_000u64;
    let mut panel = app("mode-request-panel-idle");
    panel.backend = tinshell_applets::Backend::empty();
    panel.set_screen_size(1440.0, 900.0);
    panel.apply_overflow_mode(OverflowMode::Show);
    panel.commit_position("bottom-middle");
    panel.sync_model_visibility();
    panel.register_window(WindowId(1), DockWindowRole::Pill);
    panel.router.note_geometry_commit(-1000.0);
    panel.tick(t0);
    panel.open_panel_from_route(
        "volume",
        crate::input::PanelOrigin::Pointer,
        t0 as f64,
        true,
    );
    assert!(panel.panel_hub.is_open());
    assert!(panel.live.panel_open("volume"));

    panel.apply_overflow_mode_at(OverflowMode::Hide, t0);
    assert_eq!(panel.state.overflow_mode(), "hide");
    assert_eq!(
        panel.pending_overflow_transition,
        Some(OverflowMode::Hide),
        "mode request waits for an open applet panel"
    );
    assert_eq!(panel.row.mode(), OverflowMode::Show);
    assert!(!panel.row.is_overflow_transitioning());
    assert!(
        panel.live.panel_open("volume"),
        "queued request leaves panel open"
    );
    assert!(!panel.live.is_closing("volume"));

    let mut t = t0 + 10;
    panel.handle_window_event(
        &WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff1b),
            utf8: None,
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
        t,
    );
    let mut saw_motion = false;
    for _ in 0..2_000 {
        let deadline = panel.next_deadline_ms().unwrap_or(t + 16);
        t = deadline.max(t + 1);
        panel.tick(t);
        if panel.row.is_overflow_transitioning() {
            saw_motion = true;
            assert!(!panel.panel_hub.is_open());
            assert!(panel.live.panel_growths().is_empty());
            assert!(panel.row.panel_open_set().is_empty());
            break;
        }
    }
    assert!(saw_motion, "mode motion starts after the panel closes");

    let mut hovered = app("mode-request-hover-idle");
    hovered.backend = tinshell_applets::Backend::empty();
    hovered.set_screen_size(1440.0, 900.0);
    hovered.apply_overflow_mode(OverflowMode::Show);
    hovered.commit_position("bottom-middle");
    hovered.sync_model_visibility();
    hovered.register_window(WindowId(1), DockWindowRole::Pill);
    hovered.router.note_geometry_commit(-1000.0);
    hovered.tick(t0);
    let (x, y) = point_for(&hovered, "volume");
    hovered.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Enter,
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        t0,
    );
    assert!(hovered.router.hover_target.is_some());
    hovered.apply_overflow_mode_at(OverflowMode::Hide, t0);
    assert_eq!(
        hovered.pending_overflow_transition,
        Some(OverflowMode::Hide),
        "mode request waits while the pointer is on the dock"
    );
    assert_eq!(hovered.row.mode(), OverflowMode::Show);
    assert!(!hovered.row.is_overflow_transitioning());
    hovered.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Leave,
            source: RuntimeInputSource::Pointer,
            x: 0.0,
            y: 0.0,
            modifiers: Default::default(),
            serial: None,
        },
        t0 + 10,
    );
    assert!(hovered.router.hover_target.is_none());
    assert!(hovered.router.last_pointer.is_none());
    let mut t = t0 + 10;
    let mut saw_motion = false;
    for _ in 0..2_000 {
        let deadline = hovered.next_deadline_ms().unwrap_or(t + 16);
        t = deadline.max(t + 1);
        hovered.tick(t);
        if hovered.row.is_overflow_transitioning() {
            saw_motion = true;
            break;
        }
    }
    assert!(saw_motion, "mode motion starts after the pointer leaves");
}

#[test]
fn auto_and_reverse_transitions_wait_for_overflow_close_and_interrupt_to_target() {
    let make_app = app;
    // Hide -> Auto queues while the overflow panel and reveal fan are open.
    let mut app = make_app("auto-transition-wait");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let hide_slot = app.row.entry("overflow").unwrap().slot;
    app.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        1_000.0,
        true,
    );
    let mut t = 1_000u64;
    let reveal_limit = t
        + crate::row::overflow_eval_duration_ms(
            app.typed_config
                .timing
                .pill_anim
                .max(app.typed_config.timing.appear_anim),
        ) as u64
        + 5_000;
    while app.row.is_revealing() || app.live.panel.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        assert!(t < reveal_limit, "overflow reveal did not settle");
    }
    assert!(app.row.is_revealed());
    assert!(app.live.panel_open("overflow"));
    app.run_step_action("overflow", 2, t);
    assert_eq!(app.state.overflow_mode(), "auto");
    assert_eq!(app.pending_overflow_transition, Some(OverflowMode::Auto));
    assert_eq!(app.row.mode(), OverflowMode::Hide);
    assert!(!app.row.is_overflow_transitioning());
    assert!(!app.row.blocks_interaction());
    assert!(app.row.is_revealed());
    assert!(app.live.panel_open("overflow"));
    assert_eq!(app.row.entry("overflow").unwrap().slot, hide_slot);
    assert!(
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            t,
        )
        .is_empty()
    );
    let mut saw_motion = false;
    for _ in 0..800 {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        if app.row.is_overflow_transitioning() {
            saw_motion = true;
            assert_eq!(app.row.mode(), OverflowMode::Auto);
            assert_eq!(app.pending_overflow_transition, None);
            assert!(app.row.blocks_interaction());
            assert!(app.row.transition_pill_span().is_some());
            break;
        }
        assert!(!app.row.blocks_interaction(), "waiting stays interactive");
    }
    assert!(saw_motion, "hide->auto motion starts after overflow close");
    let duration =
        app.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let settle_limit = t + (2.0 * duration) as u64 + 5_000;
    while app.row.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        assert!(t < settle_limit, "hide->auto did not settle");
    }
    assert!(!app.row.blocks_interaction());
    assert!(!app.row.is_animating());
    assert_eq!(app.row.mode(), OverflowMode::Auto);
    let visible = app.row.visible_names();
    assert!(!visible.is_empty());
    for dial in ["battery", "volume", "brightness"] {
        assert!(
            !visible.contains(&dial.to_string()),
            "{dial} hidden in auto"
        );
    }
    for entry in app.row.entries() {
        if entry.name == "overflow" {
            assert!(!entry.hidden);
        } else {
            assert_eq!(!entry.hidden, visible.contains(&entry.name));
        }
    }
    assert!(app.row.next_deadline_ms(t as f64).is_none());

    // Show -> Hide queues while the overflow panel is open and settles to
    // hide when the pending request is interrupted.
    let mut waiting = make_app("reverse-transition-wait");
    waiting.backend = tinshell_applets::Backend::empty();
    waiting.set_screen_size(1440.0, 900.0);
    waiting.apply_overflow_mode(OverflowMode::Show);
    waiting.commit_position("bottom-middle");
    waiting.sync_model_visibility();
    waiting.register_window(WindowId(1), DockWindowRole::Pill);
    waiting.router.note_geometry_commit(-1000.0);
    waiting.tick(1_000);
    waiting.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        1_000.0,
        true,
    );
    assert!(waiting.overflow_panel_busy());
    waiting.run_step_action("overflow", 0, 1_000);
    assert_eq!(waiting.state.overflow_mode(), "hide");
    assert_eq!(
        waiting.pending_overflow_transition,
        Some(OverflowMode::Hide)
    );
    assert_eq!(waiting.row.mode(), OverflowMode::Show);
    assert!(!waiting.row.is_overflow_transitioning());
    assert!(!waiting.row.blocks_interaction());
    waiting.set_screen_size(900.0, 1440.0);
    assert_eq!(waiting.pending_overflow_transition, None);
    assert!(!waiting.row.is_overflow_transitioning());
    assert!(!waiting.row.blocks_interaction());
    assert_eq!(waiting.row.mode(), OverflowMode::Hide);
    assert_eq!(waiting.state.overflow_mode(), "hide");
    let offsets = waiting
        .row
        .compute_offsets_for(waiting.row.geometry(), false);
    for entry in waiting.row.entries() {
        assert_eq!(entry.slot, offsets[&entry.name]);
        if entry.name == "overflow" {
            assert!(!entry.hidden);
        } else {
            assert!(
                entry.hidden,
                "{} hidden after interrupted hide request",
                entry.name
            );
        }
    }

    // An active reverse transition interrupted by a resize settles to hide.
    let mut active = make_app("reverse-transition-active-interrupt");
    active.backend = tinshell_applets::Backend::empty();
    active.set_screen_size(1440.0, 900.0);
    active.apply_overflow_mode(OverflowMode::Show);
    active.commit_position("bottom-middle");
    active.sync_model_visibility();
    active.register_window(WindowId(1), DockWindowRole::Pill);
    active.router.note_geometry_commit(-1000.0);
    active.tick(1_000);
    active.apply_overflow_mode_at(OverflowMode::Hide, 1_000);
    assert!(active.row.is_overflow_transitioning());
    assert!(active.row.blocks_interaction());
    assert_eq!(active.row.mode(), OverflowMode::Hide);
    let duration =
        active.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let mid = 1_000 + (duration * 0.25).round() as u64;
    active.tick(mid);
    assert!(active.row.is_overflow_transitioning());
    active.set_screen_size(900.0, 1440.0);
    assert!(!active.row.blocks_interaction());
    assert!(!active.row.is_overflow_transitioning());
    assert!(active.pending_overflow_transition.is_none());
    assert_eq!(active.row.mode(), OverflowMode::Hide);
    assert_eq!(active.state.overflow_mode(), "hide");
    assert!(active.row.next_deadline_ms(mid as f64).is_none());
    let offsets = active.row.compute_offsets_for(active.row.geometry(), false);
    for entry in active.row.entries() {
        assert_eq!(entry.slot, offsets[&entry.name]);
        if entry.name == "overflow" {
            assert!(!entry.hidden);
        } else {
            assert!(
                entry.hidden,
                "{} hidden after active reverse interrupt",
                entry.name
            );
        }
    }
}

#[test]
fn hide_to_show_pending_request_cancels_when_hide_reselected() {
    let mut app = app("hide-show-cancel");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let hide_slot = app.row.entry("overflow").unwrap().slot;

    app.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        1_000.0,
        true,
    );
    let mut t = 1_000u64;
    while app.row.is_revealing() || app.live.panel.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
    }
    assert!(app.row.is_revealed());

    app.run_step_action("overflow", 1, t);
    assert_eq!(app.state.overflow_mode(), "show");
    assert!(app.pending_overflow_transition.is_some());
    assert!(!app.row.blocks_interaction());

    // Selecting Hide again abandons the queued Show without closing the overflow.
    t += 10;
    app.run_step_action("overflow", 0, t);
    assert_eq!(app.state.overflow_mode(), "hide");
    assert!(app.pending_overflow_transition.is_none());
    assert!(!app.row.is_overflow_transitioning());
    assert!(!app.row.blocks_interaction());
    assert!(app.row.is_revealed());
    assert!(app.live.panel_open("overflow"));
    assert!(!app.live.is_closing("overflow"));
    assert!(!app.row.has_collapse_deadline());
    assert_eq!(app.row.entry("overflow").unwrap().slot, hide_slot);

    t += app.typed_config.timing.overflow_idle.ceil() as u64 + 100;
    app.tick(t);
    assert_eq!(app.row.mode(), OverflowMode::Hide);
    assert!(!app.row.is_overflow_transitioning());
    assert!(app.row.is_revealed());
}

#[test]
fn hide_to_show_resize_interrupt_settles_show_and_clears_block() {
    let new_app = app;
    let mut app = app("hide-show-interrupt");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    app.apply_overflow_mode_at(OverflowMode::Show, 1_000);
    assert!(app.row.blocks_interaction());
    app.tick(1_150);
    assert!(app.row.blocks_interaction());
    app.set_screen_size(900.0, 1440.0);
    assert!(!app.row.blocks_interaction());
    assert!(!app.row.is_overflow_transitioning());
    assert!(app.pending_overflow_transition.is_none());
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert_eq!(app.state.overflow_mode(), "show");
    let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
    for entry in app.row.entries() {
        if entry.name == "overflow" || !entry.hidden {
            assert_eq!(entry.slot, offsets[&entry.name]);
        }
    }
    assert!(app.row.next_deadline_ms(1_150.0).is_none());

    // Output rotation interrupts the transition and settles in the rotated geometry.
    let mut rotated = new_app("hide-show-output-rotate");
    rotated.backend = tinshell_applets::Backend::empty();
    rotated.apply_outputs(&[OutputInfo {
        id: OutputId(1),
        x: 0,
        y: 0,
        mode_width: 2880,
        mode_height: 1800,
        scale: 2,
        transform: OutputTransform::Normal,
        ..OutputInfo::default()
    }]);
    rotated.apply_overflow_mode(OverflowMode::Hide);
    rotated.commit_position("bottom-middle");
    rotated.sync_model_visibility();
    rotated.register_window(WindowId(1), DockWindowRole::Pill);
    rotated.router.note_geometry_commit(-1000.0);
    rotated.tick(1_000);
    rotated.apply_overflow_mode_at(OverflowMode::Show, 1_000);
    rotated.tick(1_150);
    assert!(rotated.row.blocks_interaction());
    rotated.handle_runtime_event(
        RuntimeEvent::Output(OutputEvent {
            output: OutputInfo {
                id: OutputId(1),
                x: 0,
                y: 0,
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                transform: OutputTransform::Rotate90,
                ..OutputInfo::default()
            },
            change: Default::default(),
        }),
        1_200,
    );
    assert_eq!(rotated.screen_size, (900.0, 1440.0));
    assert!(!rotated.row.blocks_interaction());
    assert!(!rotated.row.is_overflow_transitioning());
    assert_eq!(rotated.row.mode(), OverflowMode::Show);
    let offsets = rotated
        .row
        .compute_offsets_for(rotated.row.geometry(), false);
    for entry in rotated.row.entries() {
        if entry.name == "overflow" || !entry.hidden {
            assert_eq!(entry.slot, offsets[&entry.name]);
        }
    }

    // A config reload interruption also settles Show and clears the block.
    let mut reloaded = new_app("hide-show-config-interrupt");
    reloaded.backend = tinshell_applets::Backend::empty();
    reloaded.set_screen_size(1440.0, 900.0);
    reloaded.apply_overflow_mode(OverflowMode::Hide);
    reloaded.commit_position("bottom-middle");
    reloaded.sync_model_visibility();
    reloaded.register_window(WindowId(1), DockWindowRole::Pill);
    reloaded.router.note_geometry_commit(-1000.0);
    reloaded.tick(1_000);
    reloaded.apply_overflow_mode_at(OverflowMode::Show, 1_000);
    reloaded.tick(1_150);
    assert!(reloaded.row.blocks_interaction());
    reloaded.sync_config();
    assert!(!reloaded.row.blocks_interaction());
    assert!(!reloaded.row.is_overflow_transitioning());
    assert!(reloaded.pending_overflow_transition.is_none());
    assert_eq!(reloaded.row.mode(), OverflowMode::Show);
    assert_eq!(reloaded.state.overflow_mode(), "show");
    assert!(reloaded.row.next_deadline_ms(1_150.0).is_none());
}

fn assert_overflow_frame_bounds(app: &mut DockApp, label: &str) {
    let spec = app.layer_specs()[0].clone();
    let (width, height) = spec.wire_size();
    let icon = app.typed_config.layout.icon_size;
    let geometry = app.row.geometry().clone();
    let (row_len, grow_len) = match geometry.grow_axis {
        crate::layout::Axis::Y => (f64::from(width), f64::from(height)),
        crate::layout::Axis::X => (f64::from(height), f64::from(width)),
    };
    let expected_row_len = app.router.band_len.max(icon).round();
    assert_eq!(
        row_len, expected_row_len,
        "{label}: layer row extent differs from band {}",
        geometry.position
    );
    let mut surface = app.render_window("pill", width, height, 1.0).unwrap();
    assert_eq!(
        (surface.width() as u32, surface.height() as u32),
        (width, height),
        "{label}: buffer differs from layer size"
    );
    let entries: Vec<_> = app
        .row
        .entries()
        .iter()
        .filter(|entry| !entry.hidden)
        .cloned()
        .collect();
    for entry in &entries {
        let row_coord = entry.slot - app.router.band_start;
        assert!(
            row_coord >= -0.5 && row_coord + icon <= row_len + 0.5,
            "{label}: {} at {row_coord} box {icon} outside row extent {row_len} (bandStart={} slot={} panelOpen={} panelOh={})",
            entry.name,
            app.router.band_start,
            entry.slot,
            entry.panel_open,
            entry.panel_oh
        );
        assert!(
            entry.panel_oh <= grow_len + 0.5,
            "{label}: {} panel {:.1} exceeds grow extent {grow_len}",
            entry.name,
            entry.panel_oh
        );
    }
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    for entry in &entries {
        let row0 = (entry.slot - app.router.band_start).round().max(0.0) as usize;
        let grow_px = if entry.panel_open {
            entry.panel_oh.round() as usize
        } else {
            icon.round() as usize
        };
        let grow0 = if geometry.grow_dir < 0 {
            grow_len.round() as usize - grow_px.min(grow_len.round() as usize)
        } else {
            0
        };
        let (x0, y0, bw, bh) = match geometry.grow_axis {
            crate::layout::Axis::Y => (row0, grow0, icon.round() as usize, grow_px),
            crate::layout::Axis::X => (grow0, row0, grow_px, icon.round() as usize),
        };
        let mut painted = 0u32;
        for y in y0..(y0 + bh).min(height as usize) {
            for x in x0..(x0 + bw).min(width as usize) {
                if data[y * stride + x * 4 + 3] > 0 {
                    painted += 1;
                }
            }
        }
        assert!(
            painted > 0,
            "{label}: {} has no painted pixels in box x={x0} y={y0} w={bw} h={bh} surface={width}x{height}",
            entry.name
        );
    }
}

#[test]
fn overflow_transition_frames_fit_layer_extent() {
    for position in crate::layout::POSITIONS {
        let mut app = app("overflow-bounds");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        app.commit_position(position);
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        assert_overflow_frame_bounds(&mut app, &format!("{position} resting"));
        let (ox, oy) = applet_point(&app, "overflow");
        send_pointer(
            &mut app,
            PointerKind::Press(PRIMARY_POINTER_BUTTON),
            ox,
            oy,
            1_000,
        );
        send_pointer(
            &mut app,
            PointerKind::Release(PRIMARY_POINTER_BUTTON),
            ox,
            oy,
            1_010,
        );
        let mut t = 1_000u64;
        assert_overflow_frame_bounds(&mut app, &format!("{position} reveal-start"));
        let reveal_limit = t
            + crate::row::overflow_eval_duration_ms(
                app.typed_config
                    .timing
                    .pill_anim
                    .max(app.typed_config.timing.appear_anim),
            ) as u64
            + 5_000;
        while app.row.is_revealing() || app.live.panel.is_animating() {
            t = app.next_deadline_ms().expect("reveal deadline").max(t + 1);
            app.tick(t);
            assert_overflow_frame_bounds(&mut app, &format!("{position} revealing t={t}"));
            assert!(t < reveal_limit, "{position}: reveal stuck at t={t}");
        }
        app.close_overflow_panel(t as f64);
        let names: Vec<String> = app.row.entries().iter().map(|e| e.name.clone()).collect();
        for name in names {
            app.row.cursor_leave(&name, t as f64);
        }
        let collapse_limit = t
            + 2 * crate::row::overflow_eval_duration_ms(
                app.typed_config
                    .timing
                    .pill_anim
                    .max(app.typed_config.timing.appear_anim),
            ) as u64
            + 10_000;
        while app.row.is_revealed() || app.row.is_animating() || app.live.panel.is_animating() {
            t = app
                .next_deadline_ms()
                .expect("collapse deadline")
                .max(t + 1);
            app.tick(t);
            assert_overflow_frame_bounds(&mut app, &format!("{position} collapsing t={t}"));
            assert!(t < collapse_limit, "{position} stuck at t={t}");
        }
        assert_overflow_frame_bounds(&mut app, &format!("{position} collapsed"));
    }
}

#[test]
fn status_visibility_changes_animate_through_overflow_under_layer_extent() {
    let mut app = app("status-anim");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("bottom-right");
    app.models.wifi.enabled = true;
    app.models.wifi.hidden = false;
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    assert_overflow_frame_bounds(&mut app, "status resting");
    let hidden_width = app.layer_specs()[0].wire_size().0;
    assert!(!app.row.entry("wifi").unwrap().hidden);
    app.models.wifi.hidden = true;
    app.sync_model_visibility();
    assert!(
        app.row.is_overflow_transitioning(),
        "status hide transitions"
    );
    assert!(app.row.blocks_interaction());
    let duration =
        app.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let mut t = 1_000u64;
    let settle_limit = t + (2.0 * duration) as u64 + 5_000;
    let mut saw_occluder = false;
    while app.row.is_animating() {
        t = app
            .next_deadline_ms()
            .expect("status hide frame")
            .max(t + 1);
        app.tick(t);
        assert_overflow_frame_bounds(&mut app, &format!("status hiding t={t}"));
        if app.row.transition_occluder_slot().is_some() {
            saw_occluder = true;
        }
        assert!(t < settle_limit, "status hide stuck at {t}");
    }
    assert!(saw_occluder, "hide sweep uses the eclipse occluder");
    assert!(!app.row.blocks_interaction());
    assert_overflow_frame_bounds(&mut app, "status hidden");
    assert!(app.row.entry("wifi").unwrap().hidden);
    assert_eq!(
        app.layer_specs()[0].wire_size().0,
        hidden_width,
        "preallocated layer keeps its extent when applets hide"
    );

    app.tick(t + 1_000);
    app.models.wifi.hidden = false;
    app.sync_model_visibility();
    assert!(
        app.row.is_overflow_transitioning(),
        "status unhide transitions"
    );
    assert!(app.row.blocks_interaction());
    let wifi_target = app.row.compute_offsets_for(app.row.geometry(), false)["wifi"];
    let mut saw_slide = false;
    let mut saw_appear = false;
    t += 1_000;
    let settle_limit = t + (2.0 * duration) as u64 + 5_000;
    while app.row.is_animating() {
        t = app
            .next_deadline_ms()
            .expect("status unhide frame")
            .max(t + 1);
        app.tick(t);
        assert_overflow_frame_bounds(&mut app, &format!("status unhiding t={t}"));
        if let Some(wifi) = app.row.entry("wifi")
            && !wifi.hidden
        {
            saw_slide = true;
            saw_appear = !wifi.hidden;
        }
        assert!(t < settle_limit, "status unhide stuck at {t}");
    }
    assert!(saw_slide, "unhide reveals wifi during the sweep");
    assert!(saw_appear, "unhide uses full-alpha eclipse reveal");
    assert!(!app.row.blocks_interaction());
    let wifi = app.row.entry("wifi").unwrap();
    assert!(!wifi.hidden && !wifi.suppressed);
    assert_eq!(wifi.slot, wifi_target);
    assert!(app.row.next_deadline_ms(t as f64).is_none());
    assert_overflow_frame_bounds(&mut app, "status visible");
}

#[test]
fn auto_mode_status_leave_matches_overflow_reveal_timeline() {
    let mut app = app("auto-shared-leave");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.models.wifi.enabled = true;
    app.models.wifi.hidden = false;
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    app.row.settle_animations();
    let geometry = app.row.geometry().clone();
    let before = app.row.compute_offsets_for(&geometry, false);
    let duration =
        app.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;

    app.models.wifi.hidden = true;
    app.sync_model_visibility();
    assert!(app.row.is_overflow_transitioning());
    assert!(app.row.blocks_interaction());
    let after = app.row.compute_offsets_for(&geometry, false);
    let mut t = 1_000u64;
    let settle_limit = t + (2.0 * duration) as u64 + 5_000;
    let mut saw_occluder = false;
    while app.row.is_animating() {
        t = app.next_deadline_ms().expect("hide frame").max(t + 1);
        app.tick(t);
        if app.row.transition_occluder_slot().is_some() {
            saw_occluder = true;
        }
        assert!(t < settle_limit, "hide did not settle at {t}");
    }
    assert!(saw_occluder, "hide uses the eclipse sweep");
    assert!(!app.row.blocks_interaction());
    let entry = app.row.entry("wifi").unwrap();
    assert!(entry.hidden);
    assert_eq!(entry.slot, after["wifi"]);
    assert!(app.row.next_deadline_ms(t as f64).is_none());
    assert!(!app.row.has_collapse_deadline());

    app.tick(t + 1_000);
    app.models.wifi.hidden = false;
    app.sync_model_visibility();
    assert!(app.row.is_overflow_transitioning());
    assert!(app.row.blocks_interaction());
    let wifi_start = before["wifi"];
    let mut t = app.host_now_ms;
    let settle_limit = t + (2.0 * duration) as u64 + 5_000;
    let mut saw_reveal = false;
    while app.row.is_animating() {
        t = app.next_deadline_ms().expect("unhide frame").max(t + 1);
        app.tick(t);
        let entry = app.row.entry("wifi").unwrap();
        if !entry.hidden {
            assert_eq!(entry.slot, wifi_start);
            saw_reveal = true;
        }
        assert!(t < settle_limit, "unhide did not settle at {t}");
    }
    assert!(saw_reveal, "unhide reveals wifi under the eclipse");
    assert!(!app.row.blocks_interaction());
    let entry = app.row.entry("wifi").unwrap();
    assert!(
        !entry.hidden && !entry.suppressed,
        "wifi={entry:?} mode={:?} modelHidden={} debug={}",
        app.row.mode(),
        app.models.wifi.hidden,
        app.row.debug_info()
    );
    assert_eq!(entry.slot, wifi_start);
    assert!(!app.row.is_animating());
    assert!(app.row.next_deadline_ms(t as f64).is_none());
    assert!(!app.row.has_collapse_deadline());
}

fn settle_applet_visibility_movement(app: &mut DockApp, mut t: u64) -> u64 {
    let limit = t + 40_000;
    while app.row.is_overflow_transitioning() {
        assert!(
            app.row.blocks_interaction(),
            "movement transition keeps input blocked"
        );
        let deadline = app
            .next_deadline_ms()
            .expect("visibility movement frame deadline");
        t = deadline.max(t + 1);
        app.tick(t);
        assert!(t < limit, "visibility movement did not settle at {t}");
    }
    assert!(!app.row.blocks_interaction());
    t
}

fn press_at(app: &mut DockApp, window: WindowId, x: f64, y: f64, now_ms: u64) -> bool {
    !app.handle_window_event(
        &WindowEvent::Pointer {
            window,
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        now_ms,
    )
    .is_empty()
}

#[test]
fn applet_visibility_movement_blocks_pointer_touch_wheel_and_click_until_settle() {
    let mut app = app("applet-visibility-lock");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("bottom-middle");
    app.models.wifi.hidden = false;
    app.models.bluetooth.hidden = false;
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.register_window(WindowId(2), DockWindowRole::Menu);
    app.register_window(WindowId(3), DockWindowRole::Corner);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let mut t = settle_applet_visibility_movement(&mut app, 1_000);
    let (px, py) = point_for(&app, "performance");
    assert!(!app.row.blocks_interaction());

    // Seed hover, touch, menu and pointer state before the move starts.
    app.row.cursor_enter("performance", t as f64);
    app.router.hover_target = Some("performance".to_string());
    app.router.last_pointer = Some((px, py));
    app.set_touch_hold(7, true, t as f64);
    assert!(app.touch_hold_active());
    app.menus.open = Some(MenuKind::Wifi);
    app.sync_open_menu_panel();

    // Two applets leave the auto row together and move into overflow.
    app.models.wifi.hidden = true;
    app.models.bluetooth.hidden = true;
    app.sync_model_visibility();
    assert!(app.row.is_overflow_transitioning());
    assert!(app.row.blocks_interaction());
    assert!(app.row.cursor_inside().is_empty());
    assert!(app.router.hover_target.is_none());
    assert!(app.router.last_pointer.is_none());
    assert!(!app.touch_hold_active());
    assert!(app.menus.open.is_none());

    let touch_down = |app: &mut DockApp, now_ms: u64| {
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Down,
                id: 3,
                x: px,
                y: py,
            },
            now_ms,
        )
    };
    assert!(!press_at(&mut app, WindowId(1), px, py, t));
    assert!(!press_at(&mut app, WindowId(2), 10.0, 10.0, t));
    assert!(!press_at(&mut app, WindowId(3), 10.0, 10.0, t));
    assert!(touch_down(&mut app, t).is_empty());
    assert!(
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Enter,
                source: RuntimeInputSource::Pointer,
                x: px,
                y: py,
                modifiers: Default::default(),
                serial: None,
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Axis { dx: 0.0, dy: 80.0 },
                source: RuntimeInputSource::Pointer,
                x: px,
                y: py,
                modifiers: Default::default(),
                serial: None,
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.handle_window_event(
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::ScrollAxis {
                    dx: 0.0,
                    dy: 24.0,
                    source: tinshell_app::AxisSource::Finger,
                    stop: false,
                    timestamp_ms: t,
                },
                source: RuntimeInputSource::Pointer,
                x: px,
                y: py,
                modifiers: Default::default(),
                serial: None,
            },
            t,
        )
        .is_empty()
    );
    assert!(
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            t,
        )
        .is_empty()
    );
    assert!(app.panel_hub.current().is_none());
    assert!(!app.touch_hold_active());
    assert!(app.row.cursor_inside().is_empty());

    t = settle_applet_visibility_movement(&mut app, t);
    let (px, py) = point_for(&app, "performance");
    assert!(press_at(&mut app, WindowId(1), px, py, t));
    assert_eq!(app.panel_hub.current(), Some("performance"));
    app.close_open_panel(t as f64 + 1.0);

    // Returning applets block input on the same transition path.
    app.models.wifi.hidden = false;
    app.sync_model_visibility();
    assert!(app.row.is_overflow_transitioning());
    assert!(app.row.blocks_interaction());
    assert!(!press_at(&mut app, WindowId(1), px, py, t));
    assert!(touch_down(&mut app, t).is_empty());
    assert!(app.panel_hub.current().is_none());
    t = settle_applet_visibility_movement(&mut app, t);
    let (px, py) = point_for(&app, "performance");
    assert!(press_at(&mut app, WindowId(1), px, py, t));
    assert_eq!(app.panel_hub.current(), Some("performance"));
    app.close_open_panel(t as f64 + 1.0);
}

#[test]
fn tablet_applet_visibility_movement_blocks_input_in_auto_and_show() {
    for mode in [OverflowMode::Auto, OverflowMode::Show] {
        let mut app = app(&format!("tablet-visibility-lock-{mode:?}"));
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(mode);
        app.commit_position("bottom-middle");
        app.models.tablet_seeded = true;
        app.models.tablet = false;
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        let mut t = settle_applet_visibility_movement(&mut app, 1_000);
        let (px, py) = point_for(&app, "performance");

        // Tablet applets enter the row; input stays blocked until settled.
        app.models.tablet = true;
        app.sync_model_visibility();
        assert!(app.row.is_overflow_transitioning(), "{mode:?}: activation");
        assert!(app.row.blocks_interaction());
        assert!(!press_at(&mut app, WindowId(1), px, py, t));
        assert!(
            app.handle_window_event(
                &WindowEvent::Touch {
                    window: WindowId(1),
                    phase: TouchPhase::Down,
                    id: 4,
                    x: px,
                    y: py,
                },
                t,
            )
            .is_empty()
        );
        assert!(
            app.handle_window_event(
                &WindowEvent::Pointer {
                    window: WindowId(1),
                    kind: PointerKind::Axis { dx: 0.0, dy: 60.0 },
                    source: RuntimeInputSource::Pointer,
                    x: px,
                    y: py,
                    modifiers: Default::default(),
                    serial: None,
                },
                t,
            )
            .is_empty()
        );
        assert!(app.panel_hub.current().is_none());
        t = settle_applet_visibility_movement(&mut app, t);
        let (px, py) = point_for(&app, "performance");
        assert!(press_at(&mut app, WindowId(1), px, py, t));
        assert_eq!(app.panel_hub.current(), Some("performance"));
        app.close_open_panel(t as f64 + 1.0);

        // Tablet applets leave again; the same lock covers deactivation.
        app.models.tablet = false;
        app.sync_model_visibility();
        assert!(
            app.row.is_overflow_transitioning(),
            "{mode:?}: deactivation"
        );
        assert!(app.row.blocks_interaction());
        assert!(!press_at(&mut app, WindowId(1), px, py, t));
        assert!(app.panel_hub.current().is_none());
        if mode == OverflowMode::Show {
            // Config reload interrupts the move and restores input at once.
            app.sync_config();
            assert!(!app.row.is_overflow_transitioning());
            assert!(!app.row.blocks_interaction());
        } else {
            t = settle_applet_visibility_movement(&mut app, t);
        }
        let (px, py) = point_for(&app, "performance");
        assert!(press_at(&mut app, WindowId(1), px, py, t));
        assert_eq!(app.panel_hub.current(), Some("performance"));
    }
}

#[test]
fn free_applet_movement_waits_for_overflow_close_and_unlocks_on_settle() {
    let mut app = app("free-movement-wait");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("bottom-middle");
    app.models.tablet_seeded = true;
    app.models.tablet = true;
    app.models.wifi.hidden = false;
    app.models.bluetooth.hidden = false;
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.register_window(WindowId(2), DockWindowRole::Menu);
    app.register_window(WindowId(3), DockWindowRole::Corner);
    app.router.note_geometry_commit(-1_000.0);
    app.tick(1_000);
    let mut t = settle_row_animations(&mut app, 1_000);
    app.router.note_geometry_commit(-1_000.0);
    pointer_enter(&mut app, "overflow", t + 100);
    t = settle_row_animations(&mut app, t + 200);
    assert!(app.row.is_revealed());
    let (px, py) = point_for(&app, "performance");
    let before: Vec<(String, f64, bool)> = app
        .row
        .entries()
        .iter()
        .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
        .collect();

    app.models.tablet = false;
    app.models.wifi.hidden = true;
    app.sync_model_visibility();
    assert!(app.row.has_deferred_movement());
    assert!(!app.row.is_overflow_transitioning());
    assert!(!app.row.blocks_interaction());
    for name in ["workspaces", "keyboard", "wifi"] {
        let entry = app.row.entry(name).expect(name);
        assert!(!entry.hidden, "{name} moved while overflow was open");
        let expected = before.iter().find(|(key, _, _)| key == name).unwrap();
        assert!((entry.slot - expected.1).abs() < 0.001);
        assert_eq!(entry.hidden, expected.2);
    }

    app.row.cursor_enter("performance", t as f64);
    app.router.hover_target = Some("performance".to_string());
    app.router.last_pointer = Some((px, py));
    app.set_touch_hold(7, true, t as f64);
    app.menus.open = Some(MenuKind::Wifi);
    app.sync_open_menu_panel();

    app.close_overflow_panel(t as f64);
    let mut started = false;
    for _ in 0..4_000 {
        if app.row.is_overflow_transitioning() {
            started = true;
            break;
        }
        let Some(deadline) = app.next_deadline_ms() else {
            break;
        };
        t = deadline.max(t + 1);
        app.tick(t);
    }
    assert!(
        started,
        "deferred movement did not start after overflow closed and contracted"
    );
    assert!(app.row.blocks_interaction());
    assert!(app.row.cursor_inside().is_empty());
    assert!(app.router.hover_target.is_none());
    assert!(app.router.last_pointer.is_none());
    assert!(!app.touch_hold_active());
    assert!(app.menus.open.is_none());
    assert!(!press_at(&mut app, WindowId(1), px, py, t));
    assert!(
        app.handle_window_event(
            &WindowEvent::Touch {
                window: WindowId(1),
                phase: TouchPhase::Down,
                id: 3,
                x: px,
                y: py,
            },
            t,
        )
        .is_empty()
    );
    assert!(app.panel_hub.current().is_none());

    t = settle_applet_visibility_movement(&mut app, t);
    assert!(!app.row.has_deferred_movement());
    for name in ["workspaces", "keyboard", "wifi"] {
        assert!(
            app.row.entry(name).is_some_and(|entry| entry.hidden),
            "{name} stayed visible after deferred movement"
        );
    }
    let (px, py) = point_for(&app, "performance");
    assert!(press_at(&mut app, WindowId(1), px, py, t));
    assert_eq!(app.panel_hub.current(), Some("performance"));
    app.close_open_panel(t as f64 + 1.0);
}

#[test]
fn auto_to_show_waits_for_overflow_close_then_blocks_and_settles() {
    let mut app = app("auto-show-wait");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("bottom-middle");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let mut t = 1_000u64;
    while app.row.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        assert!(t < 40_000);
    }
    app.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        t as f64,
        true,
    );
    for _ in 0..1000 {
        if app.row.is_revealed() && !app.row.is_revealing() {
            break;
        }
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
    }
    assert!(app.row.is_revealed());
    app.run_step_action("overflow", 1, t);
    assert_eq!(app.state.overflow_mode(), "show");
    assert_eq!(app.pending_overflow_transition, Some(OverflowMode::Show));
    assert_eq!(app.row.mode(), OverflowMode::Auto);
    assert!(!app.row.is_overflow_transitioning());
    assert!(!app.row.blocks_interaction());
    assert!(app.live.panel_open("overflow"));
    assert!(
        app.handle_window_event(
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
            t,
        )
        .is_empty()
    );
    let mut saw_motion = false;
    for _ in 0..4_000 {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        if app.row.is_overflow_transitioning() {
            saw_motion = true;
            assert_eq!(app.row.mode(), OverflowMode::Show);
            assert_eq!(app.pending_overflow_transition, None);
            assert!(app.row.blocks_interaction());
            assert!(app.row.transition_pill_span().is_some());
            break;
        }
        assert!(!app.row.blocks_interaction(), "waiting stays interactive");
        assert!(t < 40_000);
    }
    assert!(saw_motion, "auto->show waits for overflow close");
    let duration =
        app.typed_config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let settle_limit = t + (2.0 * duration) as u64 + 5_000;
    while app.row.is_animating() {
        t = app.next_deadline_ms().expect("auto->show frame").max(t + 1);
        app.tick(t);
        assert!(t < settle_limit, "auto->show did not settle");
    }
    assert!(!app.row.blocks_interaction());
    assert_eq!(app.row.mode(), OverflowMode::Show);
    let offsets = app.row.compute_offsets_for(app.row.geometry(), false);
    for entry in app.row.entries() {
        assert_eq!(entry.slot, offsets[&entry.name]);
        if entry.name == "overflow" || !entry.hidden {}
    }
    assert!(app.row.next_deadline_ms(t as f64).is_none());
}

#[test]
fn overflow_transitions_advance_at_output_refresh_rate_at_2x_evaluation_speed() {
    let config = crate::config::DockConfig::default();
    let interval = 1_000.0 / config.timing.framerate;
    for (from, to) in [
        (OverflowMode::Hide, OverflowMode::Show),
        (OverflowMode::Show, OverflowMode::Hide),
        (OverflowMode::Hide, OverflowMode::Auto),
        (OverflowMode::Auto, OverflowMode::Hide),
        (OverflowMode::Auto, OverflowMode::Show),
        (OverflowMode::Show, OverflowMode::Auto),
    ] {
        let mut app = app("transition-cadence");
        app.backend = tinshell_applets::Backend::empty();
        app.set_screen_size(1440.0, 900.0);
        app.apply_overflow_mode(from);
        app.commit_position("bottom-middle");
        app.sync_model_visibility();
        app.register_window(WindowId(1), DockWindowRole::Pill);
        app.router.note_geometry_commit(-1000.0);
        app.tick(1_000);
        let mut pre = 1_000u64;
        while app.row.is_animating() {
            pre = app.next_deadline_ms().unwrap_or(pre + 16).max(pre + 1);
            app.tick(pre);
        }
        app.backend_poll_deadlines.clear();
        app.clock_deadline_ms = None;
        let start = pre + 100;
        app.apply_overflow_mode_at(to, start);
        assert!(app.row.is_overflow_transitioning(), "{from:?}->{to:?} runs");
        app.tick(start);
        let label = format!("{from:?}->{to:?}");
        let mut t = start;
        let mut frames = 0u32;
        let mut changed = 0u32;
        let mut previous_fingerprint = app.scene_window_fingerprints();
        let mut min_delta = u64::MAX;
        let mut max_delta = 0u64;
        let limit = start + 20_000;
        while app.row.is_animating() {
            assert_eq!(
                app.cached_deadline_ms(),
                app.next_deadline_ms(),
                "{label}: cached host deadline must be current"
            );
            let deadline = app.cached_deadline_ms().expect("transition frame deadline");
            assert!(deadline > t, "{label}: deadline must advance at t={t}");
            let delta = deadline - t;
            min_delta = min_delta.min(delta);
            max_delta = max_delta.max(delta);
            t = deadline;
            app.host_tick(t);
            frames += 1;
            let fingerprint = app.scene_window_fingerprints();
            if fingerprint != previous_fingerprint {
                changed += 1;
            }
            previous_fingerprint = fingerprint;
            assert!(t < limit, "{label}: stuck at t={t}");
        }
        let expected = ((t - start) as f64 / interval).round() as u32;
        assert!(
            (16..=18).contains(&min_delta) && (16..=18).contains(&max_delta),
            "{label}: frame intervals {min_delta}..={max_delta} ms"
        );
        assert!(
            frames.abs_diff(expected) <= 2,
            "{label}: {frames} frames in {} ms, expected ~{expected}",
            t - start
        );
        assert!(
            changed >= frames.saturating_sub(2),
            "{label}: repaint fingerprint changed on {changed}/{frames} frames"
        );
    }
}

#[test]
fn overflow_mode_transition_frames_fit_layer_extent() {
    for position in ["bottom-right", "bottom-middle", "right-middle"] {
        for (from, to) in [
            (OverflowMode::Auto, OverflowMode::Show),
            (OverflowMode::Show, OverflowMode::Auto),
            (OverflowMode::Show, OverflowMode::Hide),
            (OverflowMode::Hide, OverflowMode::Show),
            (OverflowMode::Hide, OverflowMode::Auto),
            (OverflowMode::Auto, OverflowMode::Hide),
        ] {
            let mut app = app("mode-bounds");
            app.backend = tinshell_applets::Backend::empty();
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(from);
            app.commit_position(position);
            app.sync_model_visibility();
            app.register_window(WindowId(1), DockWindowRole::Pill);
            app.router.note_geometry_commit(-1000.0);
            app.tick(1_000);
            let mut t = 1_000u64;
            while app.row.is_animating() {
                t = app.next_deadline_ms().expect("startup frame").max(t + 1);
                app.tick(t);
            }
            app.apply_overflow_mode_at(to, t);
            let label = format!("{position} {from:?}->{to:?}");
            assert_overflow_frame_bounds(&mut app, &format!("{label} start t={t}"));
            let duration = app.typed_config.timing.pill_anim
                * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
            let settle_limit = t + (2.0 * duration) as u64 + 5_000;
            while app.row.is_animating() {
                t = app.next_deadline_ms().expect("mode frame").max(t + 1);
                app.tick(t);
                assert_overflow_frame_bounds(&mut app, &format!("{label} t={t}"));
                assert!(t < settle_limit, "{label} stuck t={t}");
            }
            app.tick(t + 1);
            assert_overflow_frame_bounds(&mut app, &format!("{label} settled"));
        }
    }
}

#[test]
fn overflow_reveal_and_collapse_frames_stay_painted_with_preallocated_band() {
    let mut app = app("overflow-frames");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    app.commit_position("top-right");
    app.sync_model_visibility();
    app.register_window(WindowId(1), DockWindowRole::Pill);
    app.router.note_geometry_commit(-1000.0);
    app.tick(1_000);
    let resting_spec = app.layer_specs()[0].clone();
    let (x, y) = applet_point(&app, "overflow");
    app.handle_window_event(
        &WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Press(PRIMARY_POINTER_BUTTON),
            source: RuntimeInputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        },
        1_000,
    );
    assert!(app.row.is_revealing());
    assert_eq!(app.layer_specs()[0].wire_size(), resting_spec.wire_size());
    assert_eq!(app.layer_specs()[0].margins, resting_spec.margins);
    let eval_duration = crate::row::overflow_eval_duration_ms(
        app.typed_config
            .timing
            .pill_anim
            .max(app.typed_config.timing.appear_anim),
    );
    let eval_frames = (eval_duration / 16.0).ceil() as usize + 100;
    let mut t = 1_000u64;
    assert_pill_frame_opaque(&mut app, "reveal-start");
    for _ in 0..eval_frames {
        t += 16;
        app.tick(t);
        assert_pill_frame_opaque(&mut app, "revealing");
    }
    assert!(!app.row.is_revealing());

    app.finalize_overflow_close(t as f64);
    t += app.typed_config.timing.overflow_idle.ceil() as u64 + 1;
    app.tick(t);
    assert_pill_frame_opaque(&mut app, "collapse-start");
    let mut settled = false;
    for _ in 0..eval_frames {
        t += 16;
        app.tick(t);
        assert_pill_frame_opaque(&mut app, "collapsing");
        if !app.row.is_animating()
            && !app.row.is_revealing()
            && app.layer_specs()[0].wire_size() == resting_spec.wire_size()
        {
            settled = true;
            break;
        }
    }
    assert!(
        settled,
        "collapse must settle back to the resting band: spec={:?} resting={:?} anim={} rev={} revealed={} band={}",
        app.layer_specs()[0].wire_size(),
        resting_spec.wire_size(),
        app.row.is_animating(),
        app.row.is_revealing(),
        app.row.is_revealed(),
        app.router.band_len
    );
}

fn media_ring_pixels(app: &DockApp, key: &str, panel_open: bool, growth: f64) -> usize {
    let sample = app.samples.get(key).cloned().expect("live sample");
    let mut samples = BTreeMap::new();
    samples.insert(key.to_string(), sample);
    let geometry = app.row.geometry().clone();
    let scene = crate::render::DockScene::manual(
        &app.typed_config,
        &geometry,
        vec![crate::render::SceneEntry {
            name: key.to_string(),
            slot: 0.0,
            hidden: false,
            suppressed: false,
            panel_open,
            panel_oh: crate::live::growth_oh(&app.typed_config, growth),
        }],
        &app.clock,
        &samples,
    );
    let mut surface = crate::render::render_scene_surface(&scene, 2.0).unwrap();
    surface.flush();
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    let mut pixels = 0usize;
    for y in 0..height {
        for x in 0..width {
            let i = y * stride + x * 4;
            let b = u32::from(data[i]);
            let g = u32::from(data[i + 1]);
            let r = u32::from(data[i + 2]);
            let a = u32::from(data[i + 3]);
            if a > 20 && r > 120 && r > g + 25 && b > g + 10 {
                pixels += 1;
            }
        }
    }
    pixels
}

fn media_ring_app(name: &str, position: &str, display: usize) -> DockApp {
    let mut app = volume_app(name);
    app.set_screen_size(1440.0, 900.0);
    app.commit_position(position);
    app.router.note_geometry_commit(-1000.0);
    app.models.media.hidden = false;
    app.models.media.no_player = false;
    app.models.media.playing = true;
    app.models.media.player.clear();
    app.models.media.length_us = 200_000_000;
    app.models.media.position_us = 50_000_000;
    app.models.media.sampled_at_ms = 0.0;
    app.models.media.last_active_ms = Some(0.0);
    app.models.media.step.set_direct(display);
    app.row.set_applet_hidden("media", false);
    app.sync_model_visibility();
    app.tick(1_000);
    app.row.set_applet_hidden("media", false);
    app.models.media.step.set_direct(display);
    app.sync_model_visibility();
    app.tick(1_000);
    assert!(
        app.row.entry("media").is_some_and(|entry| !entry.hidden),
        "{name}: media applet must be visible"
    );
    app
}

#[test]
fn applet_panel_ring_frames_retract_for_stationary_option1_and_moving_selection() {
    for position in ["top-right", "bottom-middle", "right-middle", "left-middle"] {
        for (display, moving) in [(0usize, false), (2usize, true)] {
            let name = format!("ring-frames-{position}-{display}");
            let mut app = media_ring_app(&name, position, display);
            pointer_enter(&mut app, "media", 1_000);
            assert_eq!(app.live.panel.name.as_deref(), Some("media"));
            let mut now = 1_000u64;
            let mut open_frames = 0usize;
            let mut first_ring = None;
            let mut mid_ring = None;
            let mut last_ring = 0usize;
            while app.live.panel.is_animating() {
                now = app.next_deadline_ms().expect("open deadline");
                app.tick(now);
                open_frames += 1;
                let growth = app.live.panel.growth;
                let expected = ((now - 1_000) as f64 / 300.0).clamp(0.0, 1.0);
                assert!(
                    (growth - expected).abs() < 1e-9,
                    "{name}: open frame growth {growth} expected {expected}"
                );
                let Some(crate::render::LiveVisual::Step(sample)) =
                    app.samples.get("media").and_then(|s| s.visual.as_ref())
                else {
                    panic!("{name}: missing media step sample");
                };
                assert!(
                    (sample.ring_fill - (1.0 - growth)).abs() < 1e-9,
                    "{name}: ring fill {} at growth {growth}",
                    sample.ring_fill
                );
                if first_ring.is_none() {
                    first_ring = Some(media_ring_pixels(&app, "media", true, growth));
                }
                if mid_ring.is_none() && growth >= 0.5 {
                    mid_ring = Some(media_ring_pixels(&app, "media", true, growth));
                }
                if growth >= 1.0 {
                    last_ring = media_ring_pixels(&app, "media", true, growth);
                }
            }
            let first_ring = first_ring.expect("open ring frame");
            let mid_ring = mid_ring.expect("mid-open ring frame");
            assert!(open_frames >= 15, "{name}: only {open_frames} open frames");
            assert!(
                first_ring > mid_ring && mid_ring > 0,
                "{name}: opening ring should retract: {first_ring}/{mid_ring}/{last_ring}"
            );
            assert_eq!(last_ring, 0, "{name}: settled ring must be fully retracted");
            if !moving {
                assert_eq!(
                    app.models.media.step.display, 0.0,
                    "{name}: option 1 circle stays at the origin"
                );
            }

            pointer_leave(&mut app, now + 1_000);
            app.tick(now + 1_220);
            assert!(
                app.live.panel.closing,
                "{name}: leave grace did not start close"
            );
            let close_start = now + 1_220;
            let mut stages = [0.875_f64, 0.525, 0.152];
            let mut stage = 0usize;
            let mut close_counts = Vec::new();
            while app.panel_hub.is_open() {
                let close_now = app.next_deadline_ms().expect("close deadline");
                app.tick(close_now);
                let t = ((close_now - close_start) as f64 / 300.0).clamp(0.0, 1.0);
                let expected = 1.0 - t * t * t;
                let growth = app.live.panel.growth;
                if app.panel_hub.is_open() {
                    assert!(
                        (growth - expected).abs() < 1e-9,
                        "{name}: close growth {growth} expected {expected}"
                    );
                    let Some(crate::render::LiveVisual::Step(sample)) =
                        app.samples.get("media").and_then(|s| s.visual.as_ref())
                    else {
                        panic!("{name}: missing close sample");
                    };
                    assert!((sample.ring_fill - (1.0 - growth)).abs() < 1e-9);
                }
                if stage < stages.len() && growth <= stages[stage] && app.panel_hub.is_open() {
                    close_counts.push(media_ring_pixels(&app, "media", true, growth));
                    stages[stage] = -1.0;
                    stage += 1;
                }
            }
            assert_eq!(stage, 3, "{name}: close skipped expected frame stages");
            let closed_ring = media_ring_pixels(&app, "media", false, 0.0);
            assert!(
                close_counts.windows(2).all(|pair| pair[0] < pair[1])
                    && *close_counts.last().unwrap() < closed_ring,
                "{name}: closing ring should expand back: {close_counts:?}, closed {closed_ring}"
            );
        }
    }
}

#[test]
fn continuous_panel_ring_frames_animate_when_target_equals_dock_origin() {
    for position in ["top-right", "bottom-middle", "right-middle", "left-middle"] {
        for value in [0.0_f64, 50.0] {
            let name = format!("origin-ring-{position}-{value}");
            let mut app = volume_app(&name);
            app.set_screen_size(1440.0, 900.0);
            app.commit_position(position);
            app.router.note_geometry_commit(-1000.0);
            set_volume(&mut app, value, false, SpeakerKind::Speaker, 1000.0);
            app.tick(1_000);
            pointer_enter(&mut app, "volume", 1_000);
            let mut now = 1_000u64;
            let mut mid_fill = None;
            while app.live.panel.is_animating() {
                now = app.next_deadline_ms().expect("open deadline");
                app.tick(now);
                let growth = app.live.panel.growth;
                let expected = ((now - 1_000) as f64 / 300.0).clamp(0.0, 1.0);
                assert!((growth - expected).abs() < 1e-9);
                let sample = app.samples.get("volume").unwrap().live.clone().unwrap();
                let expected_fill = crate::live::ring_fill_for(
                    &app.typed_config,
                    app.row.geometry(),
                    crate::live::growth_oh(&app.typed_config, growth),
                    value,
                );
                assert!((sample.ring_fill - expected_fill).abs() < 1e-9);
                if mid_fill.is_none() && growth >= 0.5 {
                    mid_fill = Some(sample.ring_fill);
                }
            }
            let mid_fill = mid_fill.expect("mid-open ring fill");
            if value == 0.0 {
                assert!(
                    (mid_fill - 0.5).abs() < 0.01,
                    "{name}: open ring at origin should track growth, got {mid_fill}"
                );
            } else {
                assert!(
                    mid_fill < 0.05,
                    "{name}: moving ring should already retract, got {mid_fill}"
                );
            }
            let open_fill = app
                .samples
                .get("volume")
                .unwrap()
                .live
                .clone()
                .unwrap()
                .ring_fill;
            assert!(open_fill < 0.002, "{name}: settled open fill {open_fill}");

            pointer_leave(&mut app, now + 1_000);
            app.tick(now + 1_220);
            let close_start = now + 1_220;
            let mut close_mid = None;
            while app.panel_hub.is_open() {
                let close_now = app.next_deadline_ms().expect("close deadline");
                app.tick(close_now);
                let t = ((close_now - close_start) as f64 / 300.0).clamp(0.0, 1.0);
                let expected = 1.0 - t * t * t;
                let growth = app.live.panel.growth;
                if app.panel_hub.is_open() {
                    assert!((growth - expected).abs() < 1e-9);
                }
                if close_mid.is_none() && app.panel_hub.is_open() && t >= 0.9 {
                    close_mid = Some(
                        app.samples
                            .get("volume")
                            .unwrap()
                            .live
                            .clone()
                            .unwrap()
                            .ring_fill,
                    );
                }
            }
            let close_mid = close_mid.expect("mid-close ring fill");
            assert!(
                close_mid > 0.0 && close_mid < 1.0,
                "{name}: closing ring should expand back, got {close_mid}"
            );
            let closed_fill = app
                .samples
                .get("volume")
                .unwrap()
                .live
                .clone()
                .unwrap()
                .ring_fill;
            assert!(
                (closed_fill - 1.0).abs() < 1e-9,
                "{name}: closed fill {closed_fill}"
            );
        }
    }
}

#[test]
fn pointer_cursor_marks_dock_text_entries_and_password_field_as_text() {
    let mut app = app("text-cursor");
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.backend = fake_menu_backend(&calls);
    app.menus.open = Some(MenuKind::ScreengrabSettings);
    app.sync_open_menu_panel();
    let storage_label = app.typed_config.appearance.icons.screengrab_storage.clone();
    let row = settings_row(&app, &storage_label);
    scroll_menu_to_row(&mut app, row);
    let model = app.live_menu_model().unwrap();
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_width = app.menu_row_width(model.rows.len(), panel);
    let row_rect = tinshell_draw::Rect::new(
        panel.x + crate::menu::MENU_PAD,
        panel.y + crate::menu::MENU_PAD + row as f64 * crate::menu::ROW_HEIGHT - app.menus.scroll,
        row_width,
        crate::menu::ROW_HEIGHT,
    );
    let (_surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).unwrap();
    let canvas = tinshell_draw::Canvas::new(&cr);
    let field =
        crate::menu::inline_entry_field_rect(&canvas, &app.typed_config, row_rect, &storage_label);
    assert_eq!(
        app.pointer_cursor(
            "menu",
            field.x + field.width / 2.0,
            field.y + field.height / 2.0
        ),
        tinshell_ui::CursorRole::Text
    );
    assert_eq!(
        app.pointer_cursor("menu", row_rect.x + 2.0, row_rect.y + row_rect.height / 2.0),
        tinshell_ui::CursorRole::Default
    );
    assert_eq!(
        app.pointer_cursor(
            "pill",
            field.x + field.width / 2.0,
            field.y + field.height / 2.0
        ),
        tinshell_ui::CursorRole::Default
    );

    app.menus.open = Some(MenuKind::Wifi);
    app.models.wifi.menu_scan = false;
    app.models.wifi.scanning = false;
    app.models.wifi.scan_deadline_ms = None;
    app.models.refresh_wifi_menu(&mut app.backend);
    app.models.wifi.menu_scan = false;
    app.models.wifi.scanning = false;
    app.models.wifi.scan_deadline_ms = None;
    app.models.wifi.password_for = Some("Cafe0".to_string());
    app.menus.panel_rect = None;
    app.sync_open_menu_panel();
    let model = app.live_menu_model().unwrap();
    let index = model
        .rows
        .iter()
        .position(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }))
        .expect("password entry row");
    let panel = crate::menu::shell_menu_panel(&app.typed_config, &model.rows).unwrap();
    let row_width = app.menu_row_width(model.rows.len(), panel);
    let row_rect = tinshell_draw::Rect::new(
        panel.x + crate::menu::MENU_PAD,
        panel.y + crate::menu::MENU_PAD + index as f64 * crate::menu::ROW_HEIGHT - app.menus.scroll,
        row_width,
        crate::menu::ROW_HEIGHT,
    );
    let field = crate::menu::password_entry_field_rect(row_rect, &app.typed_config);
    assert_eq!(
        app.pointer_cursor(
            "menu",
            field.x + field.width / 2.0,
            field.y + field.height / 2.0
        ),
        tinshell_ui::CursorRole::Text
    );
    let eye = crate::menu::password_eye_rect(row_rect, &app.typed_config);
    assert_eq!(
        app.pointer_cursor("menu", eye.x + eye.width / 2.0, eye.y + eye.height / 2.0),
        tinshell_ui::CursorRole::Default
    );
    assert_eq!(
        app.pointer_cursor("menu", 2.0, 2.0),
        tinshell_ui::CursorRole::Default
    );
}

#[test]
fn hide_to_show_live_paints_only_uncovered_crescent_at_first_reveal_and_halfway() {
    let config = crate::config::DockConfig::default();
    let icon = config.layout.icon_size;
    for position in ["bottom-middle", "right-middle"] {
        for scale in [1.0, 2.0] {
            let mut app = app(&format!("hide-show-live-{position}-{}", scale as u32));
            app.backend = tinshell_applets::Backend::empty();
            app.set_screen_size(1440.0, 900.0);
            app.apply_overflow_mode(OverflowMode::Hide);
            app.commit_position(position);
            app.sync_model_visibility();
            app.register_window(WindowId(1), DockWindowRole::Pill);
            app.router.note_geometry_commit(-1000.0);
            app.tick(1_000);
            let targets: Vec<String> = app
                .row
                .entries()
                .iter()
                .filter(|entry| entry.name != "overflow")
                .map(|entry| entry.name.clone())
                .collect();
            assert!(!targets.is_empty());
            let reveal_duration = crate::row::overflow_eval_duration_ms(
                app.typed_config
                    .timing
                    .pill_anim
                    .max(app.typed_config.timing.appear_anim),
            );
            let reveal_frames = (reveal_duration / 16.0).ceil() as usize + 80;
            let mut t = 1_000u64;
            app.open_panel_from_route(
                "overflow",
                crate::input::PanelOrigin::Pointer,
                1_000.0,
                true,
            );
            for _ in 0..reveal_frames {
                t += 16;
                app.tick(t);
                if !app.row.is_revealing() {
                    break;
                }
            }
            assert!(!app.row.is_revealing(), "reveal did not settle");
            app.run_step_action("overflow", 1, t);
            assert_eq!(app.state.overflow_mode(), "show");
            assert!(app.pending_overflow_transition.is_some());
            let _ = app.handle_window_event(
                &WindowEvent::Key {
                    window: WindowId(1),
                    keycode: 0,
                    keysym: Some(0xff1b),
                    utf8: None,
                    pressed: true,
                    modifiers: tinshell_app::KeyModifiers::default(),
                },
                t,
            );
            let mut visible = vec![false; targets.len()];
            let mut first_seen = vec![false; targets.len()];
            let mut halfway_seen = vec![false; targets.len()];
            let mut saw_transition = false;
            let duration = app.typed_config.timing.pill_anim
                * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
            let max_iterations = (2.0 * duration).ceil() as usize + 4_000;
            for _ in 0..max_iterations {
                t = app
                    .next_deadline_ms()
                    .unwrap_or(t + 16)
                    .max(t + 1)
                    .min(t + 2);
                app.tick(t);
                if !saw_transition {
                    if !app.row.is_overflow_transitioning() {
                        continue;
                    }
                    saw_transition = true;
                    for target in &targets {
                        let entry = app.row.entry(target).unwrap();
                        assert!(
                            entry.hidden,
                            "{position} {scale}x {target}: applet visible before the sweep"
                        );
                    }
                }
                let spec = app.layer_specs()[0].clone();
                let (width, height) = spec.wire_size();
                let occluder = app
                    .row
                    .transition_occluder_slot()
                    .map(|slot| slot - app.router.band_start);
                for (index, target) in targets.iter().enumerate() {
                    let (hidden, slot_local) = {
                        let entry = app.row.entry(target).unwrap();
                        (entry.hidden, entry.slot - app.router.band_start)
                    };
                    let painted = !hidden;
                    if !visible[index] && painted {
                        visible[index] = true;
                        let occ = occluder.unwrap_or_else(|| {
                            panic!(
                                "{position} {scale}x {target}: became visible without eclipse occluder"
                            )
                        });
                        assert!(
                            occ > slot_local - 1e-6,
                            "{position} {scale}x {target}: painted before disc eclipsed its slot occ={occ} slot={slot_local}"
                        );
                        assert_live_eclipse_frame(
                            &mut app,
                            LiveEclipseFrame {
                                target,
                                occluder: occ,
                                width,
                                height,
                                scale,
                                halfway: false,
                                label: format!("{position} {scale}x {target} first reveal"),
                            },
                        );
                        first_seen[index] = true;
                    }
                    if let Some(occ) = occluder
                        && painted
                        && !halfway_seen[index]
                        && (0.35 * icon..=0.65 * icon).contains(&(occ - slot_local))
                    {
                        assert_live_eclipse_frame(
                            &mut app,
                            LiveEclipseFrame {
                                target,
                                occluder: occ,
                                width,
                                height,
                                scale,
                                halfway: true,
                                label: format!("{position} {scale}x {target} halfway"),
                            },
                        );
                        halfway_seen[index] = true;
                    }
                }
                if first_seen.iter().all(|seen| *seen) && halfway_seen.iter().all(|seen| *seen) {
                    break;
                }
                if saw_transition
                    && !app.row.is_overflow_transitioning()
                    && !app.row.is_animating()
                    && !app.row.is_revealing()
                {
                    break;
                }
            }
            assert!(
                saw_transition,
                "{position} {scale}x: hide -> show never started"
            );
            for (index, target) in targets.iter().enumerate() {
                assert!(
                    first_seen[index],
                    "{position} {scale}x {target}: never reached first reveal frame"
                );
                assert!(
                    halfway_seen[index],
                    "{position} {scale}x {target}: never reached halfway frame"
                );
            }
        }
    }
}

#[test]
fn overflow_expansion_and_contraction_live_scenes_mask_applets_under_overflow_disc() {
    let mut app = overflow_dock_app(
        "live-expand-contract-eclipse",
        "bottom-middle",
        OverflowMode::Hide,
    );
    app.schedule_all_polls(0);
    for deadline in app.backend_poll_deadlines.values_mut() {
        *deadline = 1_000_000_000;
    }
    let icon = app.typed_config.layout.icon_size;
    let duration = crate::row::overflow_eval_duration_ms(
        app.typed_config
            .timing
            .pill_anim
            .max(app.typed_config.timing.appear_anim),
    );
    let fractions = [0.125_f64, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
    let start = 1_000u64;
    app.open_panel_from_route(
        "overflow",
        crate::input::PanelOrigin::Pointer,
        start as f64,
        true,
    );
    assert!(app.row.is_revealing());
    let mut expansion_checked = false;
    for fraction in fractions {
        let t = start + (duration * fraction) as u64;
        app.tick_with_clock(t, Some(DialTime::fixed(12, 0, 0)));
        if !app.row.is_revealing() {
            break;
        }
        let occ = app
            .row
            .transition_occluder_slot()
            .expect("expansion reveal must arm the eclipse occluder");
        let occ_local = occ - app.router.band_start;
        let spec = app.layer_specs()[0].clone();
        let (width, height) = spec.wire_size();
        let target = app
            .row
            .entries()
            .iter()
            .filter(|entry| entry.name != "overflow" && !entry.hidden)
            .find(|entry| {
                let distance = (entry.slot - occ).abs();
                (0.2 * icon..=0.8 * icon).contains(&distance)
            })
            .map(|entry| entry.name.clone());
        if let Some(target) = target {
            assert_live_eclipse_frame(
                &mut app,
                LiveEclipseFrame {
                    target: &target,
                    occluder: occ_local,
                    width,
                    height,
                    scale: 1.0,
                    halfway: true,
                    label: format!("expansion {fraction}"),
                },
            );
            expansion_checked = true;
            break;
        }
    }
    assert!(
        expansion_checked,
        "expected an applet overlapping the overflow disc during expansion"
    );

    let mut t = start + duration as u64 + 100;
    app.tick_with_clock(t, Some(DialTime::fixed(12, 0, 0)));
    assert!(!app.row.is_revealing());
    app.finalize_overflow_close(t as f64);
    t += app.typed_config.timing.overflow_idle.ceil() as u64 + 1;
    app.tick_with_clock(t, Some(DialTime::fixed(12, 0, 0)));
    assert!(app.row.is_revealing());
    assert!(!app.row.is_revealed());
    let collapse_start = t;
    let mut contraction_checked = false;
    for fraction in fractions {
        let ct = collapse_start + (duration * fraction) as u64;
        app.tick_with_clock(ct, Some(DialTime::fixed(12, 0, 0)));
        if !app.row.is_revealing() {
            break;
        }
        let occ = app
            .row
            .transition_occluder_slot()
            .expect("collapse contraction must arm the eclipse occluder");
        let occ_local = occ - app.router.band_start;
        let spec = app.layer_specs()[0].clone();
        let (width, height) = spec.wire_size();
        let target = app
            .row
            .entries()
            .iter()
            .filter(|entry| entry.name != "overflow" && !entry.hidden)
            .find(|entry| {
                let distance = (entry.slot - occ).abs();
                (0.2 * icon..=0.8 * icon).contains(&distance)
            })
            .map(|entry| entry.name.clone());
        if let Some(target) = target {
            assert_live_eclipse_frame(
                &mut app,
                LiveEclipseFrame {
                    target: &target,
                    occluder: occ_local,
                    width,
                    height,
                    scale: 1.0,
                    halfway: true,
                    label: format!("contraction {fraction}"),
                },
            );
            contraction_checked = true;
            break;
        }
    }
    assert!(
        contraction_checked,
        "expected an applet overlapping the overflow disc during contraction"
    );
}

struct LiveEclipseFrame<'a> {
    target: &'a str,
    occluder: f64,
    width: u32,
    height: u32,
    scale: f64,
    halfway: bool,
    label: String,
}

fn assert_live_eclipse_frame(app: &mut DockApp, frame: LiveEclipseFrame<'_>) {
    let LiveEclipseFrame {
        target,
        occluder,
        width,
        height,
        scale,
        halfway,
        label,
    } = frame;
    let icon = app.typed_config.layout.icon_size;
    let (actual, phys_w, phys_h) = live_pill_pixels(app, width, height, scale);
    let baseline = {
        let saved_hidden = app.row.entry(target).unwrap().hidden;
        app.row.entry_mut(target).unwrap().hidden = true;
        let result = live_pill_pixels(app, width, height, scale).0;
        app.row.entry_mut(target).unwrap().hidden = saved_hidden;
        result
    };
    let full = live_unmasked_pixels(app, width, height, scale);
    let centre = disc_centre(app, occluder, icon);
    let inside_hidden = disc_inside_diff(&actual, &baseline, phys_w, phys_h, scale, centre, icon);
    assert_eq!(
        inside_hidden, 0,
        "{label}: pixels inside the overflow disc changed (applet or its slot paints under the disc)"
    );
    let full_inside = disc_inside_diff(&full, &baseline, phys_w, phys_h, scale, centre, icon);
    if full_inside > 0 {
        let actual_inside = disc_inside_diff(&actual, &full, phys_w, phys_h, scale, centre, icon);
        assert_eq!(
            actual_inside, full_inside,
            "{label}: intersecting half must not paint inside the disc"
        );
    }
    let full_outside = disc_outside_diff(&full, &baseline, phys_w, phys_h, scale, centre, icon);
    if halfway && full_outside > 0 {
        let actual_outside =
            disc_outside_diff(&actual, &baseline, phys_w, phys_h, scale, centre, icon);
        assert!(
            actual_outside > 0,
            "{label}: uncovered crescent must paint the applet"
        );
    }
}

fn live_pill_pixels(app: &mut DockApp, width: u32, height: u32, scale: f64) -> (Vec<u8>, u32, u32) {
    let mut surface =
        <DockApp as WindowApplication>::render_window(app, "pill", width, height, scale).unwrap();
    let (phys_w, phys_h) = (surface.width() as u32, surface.height() as u32);
    (surface_pixels(&mut surface), phys_w, phys_h)
}

fn live_unmasked_pixels(app: &DockApp, width: u32, height: u32, scale: f64) -> Vec<u8> {
    let mut scene = crate::render::DockScene::from_row_in_band(
        &app.typed_config,
        &app.row,
        &app.clock,
        &app.samples,
        app.router.band_start,
        app.router.band_len,
    );
    scene.width = f64::from(width.max(1));
    scene.height = f64::from(height.max(1));
    scene.reveal_occluder = None;
    let mut surface = crate::render::render_scene_surface(&scene, scale).unwrap();
    surface_pixels(&mut surface)
}

fn surface_pixels(surface: &mut cairo::ImageSurface) -> Vec<u8> {
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        out.extend_from_slice(&data[y * stride..y * stride + width * 4]);
    }
    out
}

fn disc_centre(app: &DockApp, occluder: f64, icon: f64) -> (f64, f64) {
    let geometry = app.row.geometry();
    let pill_height = app.typed_config.layout.pill_height;
    let flush = if geometry.grow_dir < 0 {
        pill_height - icon
    } else {
        0.0
    }
    .round();
    let slot = occluder.round();
    match geometry.grow_axis {
        crate::layout::Axis::Y => (slot + icon / 2.0, flush + icon / 2.0),
        crate::layout::Axis::X => (flush + icon / 2.0, slot + icon / 2.0),
    }
}

fn disc_inside_diff(
    actual: &[u8],
    baseline: &[u8],
    width: u32,
    height: u32,
    scale: f64,
    centre: (f64, f64),
    icon: f64,
) -> usize {
    let (cx, cy) = centre;
    let radius = icon / 2.0;
    let w = width as usize;
    let h = height as usize;
    let mut diff = 0usize;
    for py in 0..h {
        for px in 0..w {
            let lx = (px as f64 + 0.5) / scale;
            let ly = (py as f64 + 0.5) / scale;
            let dist = ((lx - cx).powi(2) + (ly - cy).powi(2)).sqrt();
            if dist < radius - 1.0 {
                let i = (px + py * w) * 4;
                if actual[i..i + 4] != baseline[i..i + 4] {
                    diff += 1;
                }
            }
        }
    }
    diff
}

fn disc_outside_diff(
    actual: &[u8],
    baseline: &[u8],
    width: u32,
    height: u32,
    scale: f64,
    centre: (f64, f64),
    icon: f64,
) -> usize {
    let (cx, cy) = centre;
    let radius = icon / 2.0;
    let w = width as usize;
    let h = height as usize;
    let mut diff = 0usize;
    for py in 0..h {
        for px in 0..w {
            let lx = (px as f64 + 0.5) / scale;
            let ly = (py as f64 + 0.5) / scale;
            let dist = ((lx - cx).powi(2) + (ly - cy).powi(2)).sqrt();
            if dist > radius + 1.0 {
                let i = (px + py * w) * 4;
                if actual[i..i + 4] != baseline[i..i + 4] {
                    diff += 1;
                }
            }
        }
    }
    diff
}

#[test]
fn mode_transition_gates_visual_activity_by_entry_visibility() {
    let mut app = app("activity-visibility");
    app.backend = tinshell_applets::Backend::empty();
    app.set_screen_size(1440.0, 900.0);
    app.apply_overflow_mode(OverflowMode::Show);
    app.commit_position("bottom-middle");
    app.router.note_geometry_commit(-1_000.0);
    app.models.apply_media_update(
        &serde_json::json!({"event": [{
            "playing": true,
            "noPlayer": false,
            "positionUs": 0,
            "lengthUs": 180_000_000,
            "player": "chromium",
            "title": "Song",
            "artist": "Artist",
            "sampledAtUs": 1_000_000
        }]}),
        &app.typed_config,
        1_000.0,
    );
    app.host_now_ms = 1_000;
    app.tick(1_000);
    assert!(app.row.applet_activity_visible("media"));
    assert!(app.models.applet_visible("media"));
    assert!(app.models.media.progress_next_ms.is_some());
    app.backend_poll_deadlines.clear();

    app.apply_overflow_mode_at(OverflowMode::Hide, 1_000);
    assert!(app.row.is_overflow_transitioning());
    assert!(
        app.row.applet_activity_visible("media"),
        "hiding media remains painted at transition start"
    );
    app.tick(1_000);
    assert!(app.models.applet_visible("media"));
    assert!(app.models.media.progress_next_ms.is_some());
    let mut t = 1_000u64;
    let mut saw_active_while_hiding = false;
    let mut saw_hidden = false;
    while app.row.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        if app.row.applet_activity_visible("media") {
            saw_active_while_hiding = true;
            assert!(
                app.models.applet_visible("media"),
                "hiding media active at {t}"
            );
            assert!(
                app.models.media.progress_next_ms.is_some(),
                "hiding media keeps progress armed at {t}"
            );
        } else {
            saw_hidden = true;
            assert!(
                !app.models.applet_visible("media"),
                "hidden media paused at {t}"
            );
            assert!(
                app.models.media.progress_next_ms.is_none(),
                "hidden media arms no progress deadline at {t}"
            );
        }
    }
    assert!(saw_active_while_hiding);
    assert!(saw_hidden);
    assert!(!app.row.applet_activity_visible("media"));
    assert!(!app.models.applet_visible("media"));
    assert!(app.models.media.progress_next_ms.is_none());
    assert!(
        app.live
            .next_deadline_ms(t as f64, &app.typed_config)
            .is_none()
    );
    assert!(
        app.models
            .next_deadline_ms(t as f64, &app.typed_config)
            .is_none(),
        "fully hidden dock arms no model deadlines"
    );

    let t0 = t + 1_000;
    app.backend_poll_deadlines.clear();
    app.tick(t0);
    app.backend_poll_deadlines.clear();
    app.apply_overflow_mode_at(OverflowMode::Show, t0);
    assert!(app.row.is_overflow_transitioning());
    assert!(
        !app.row.applet_activity_visible("media"),
        "appearing media stays hidden during pill growth"
    );
    app.tick(t0);
    assert!(!app.models.applet_visible("media"));
    assert!(app.models.media.progress_next_ms.is_none());
    let mut t = t0;
    let mut saw_paused_while_hidden = false;
    let mut resumed_at = None;
    while app.row.is_animating() {
        t = app.next_deadline_ms().unwrap_or(t + 16).max(t + 1);
        app.tick(t);
        if app.row.applet_activity_visible("media") {
            if resumed_at.is_none() {
                resumed_at = Some(t);
            }
            assert!(app.models.applet_visible("media"));
            assert!(
                app.models.media.progress_next_ms.is_some(),
                "visible media arms progress immediately at {t}"
            );
            assert!(
                app.models
                    .next_deadline_ms(t as f64, &app.typed_config)
                    .is_some(),
                "visible media arms model deadlines at {t}"
            );
        } else {
            saw_paused_while_hidden = true;
            assert!(!app.models.applet_visible("media"));
            assert!(app.models.media.progress_next_ms.is_none());
        }
    }
    assert!(saw_paused_while_hidden);
    assert!(resumed_at.is_some());
    assert!(app.row.applet_activity_visible("media"));
    assert!(app.models.applet_visible("media"));
    assert!(app.models.media.progress_next_ms.is_some());
}
