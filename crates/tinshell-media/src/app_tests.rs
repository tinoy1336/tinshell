use super::*;
use crate::pipeline::SimulatedBackend;
use crate::test_support::NoopHyprland;
use crate::test_support::scratch;
use std::path::Path;
use std::sync::mpsc;
use tinshell_app::AppIdentity;
use tinshell_paths::{MapEnv, Paths};
use tinshell_test_support::ShortTempDir;
use tinshell_ui::{Key, Modifiers};

fn env(dir: &Path) -> AppEnv {
    let map = MapEnv::new()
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
    let paths = Paths::resolve(&map).unwrap();
    AppEnv {
        identity: AppIdentity::development("media", "media"),
        paths,
    }
}

fn app(dir: &Path) -> MediaApp {
    let mut app = MediaApp::mount_with_factory(
        env(dir),
        &[],
        Box::new(|| Box::new(SimulatedBackend::new(Some(60_000_000_000)))),
    )
    .unwrap();
    app.set_hyprland(Box::new(NoopHyprland));
    app
}

fn settle_media_loads(state: &mut MediaApp) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.has_pending_loads() {
        assert!(
            std::time::Instant::now() < deadline,
            "media load did not settle"
        );
        let next = state.now_ms.max(0.0) as u64 + 20;
        state.tick(next as f64);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn png_bytes() -> Vec<u8> {
    tinshell_ui::HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(4.0, 2.0, 1.0),
        |canvas| {
            canvas.fill_rect(
                tinshell_draw::Rect::new(0.0, 0.0, 4.0, 2.0),
                tinshell_draw::Paint::new(1.0, 0.0, 0.0, 1.0),
            );
        },
    )
    .unwrap()
}

fn photo(dir: &Path) -> String {
    let path = dir.join("photo.png");
    std::fs::write(&path, png_bytes()).unwrap();
    path.to_string_lossy().into_owned()
}

fn surface_bytes(surface: &ImageSurface) -> Vec<u8> {
    surface.flush();
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(data))
        .unwrap();
    bytes
}

fn audio(dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, b"fixture").unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn active_transport_falls_back_when_the_active_window_is_a_viewer() {
    let dir = scratch("app", "active");
    let track = audio(&dir, "a.mp3");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let transport = state.active_window_id().unwrap();
    state.new_surface(Some(&image)).unwrap();
    let viewer = state.active_window_id().unwrap();
    assert_ne!(transport, viewer);
    assert_eq!(state.active_viewer_id(), Some(viewer));
    assert_eq!(state.active_transport_id(), Some(transport));
    assert_eq!(state.active_status().unwrap().title, "a");

    assert!(state.close_active());
    assert_eq!(state.active_window_id(), Some(transport));
    assert_eq!(state.active_viewer_id(), None);
    assert_eq!(state.active_transport_id(), Some(transport));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn key_routing_zoom_scroll_motion_and_space_follow_the_window_mode() {
    let dir = scratch("app", "input");
    let image = photo(&dir);
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    state.window_state_mut(id).unwrap().configure(4.0, 2.0, 1.0);
    assert!(state.handle_key(Key::Character('+'), Modifiers::default()));
    assert_eq!(state.window_state(id).unwrap().zoom_label(), "125%");
    assert!(state.handle_key(Key::Right, Modifiers::default()));
    assert!(!state.handle_key(Key::Character(' '), Modifiers::default()));
    assert!(state.handle_scroll(-15.0, true));

    state.open_path(Some(&track)).unwrap();
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Transport
    );
    state.handle_motion();
    assert!(state.window_state(id).unwrap().controls.visible);
    assert!(state.handle_key(Key::Character(' '), Modifiers::default()));
    assert!(
        state
            .active_status()
            .map(|status| status.pause)
            .unwrap_or(false)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn controls_tick_fades_out_after_the_auto_hide_timeout() {
    let dir = scratch("app", "fade");
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    state.now_ms = 0.0;
    state.handle_motion();
    state.tick(150.0);
    assert_eq!(state.window_state(id).unwrap().controls.opacity, 1.0);
    state.tick(3100.0);
    assert_eq!(
        state.window_state(id).unwrap().controls.hide_deadline_ms,
        None
    );
    state.tick(3300.0);
    state.tick(3350.0);
    assert!(!state.window_state(id).unwrap().controls.visible);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cached_still_decodes_once_and_last_close_clears_it() {
    let dir = scratch("app", "cache");
    let image = photo(&dir);
    let mut state = app(&dir);
    let first = state.cached_still(&image).unwrap();
    let second = state.cached_still(&image).unwrap();
    assert!(Rc::ptr_eq(&first, &second));
    assert_eq!(state.still_cache.len(), 1);
    state.open_path(Some(&image)).unwrap();
    assert!(state.close_active());
    assert!(state.still_cache.is_empty());
    assert!(state.cached_still("/no/such/file.png").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mpris_commands_apply_to_the_active_transport() {
    let dir = scratch("app", "mpris-cmd");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.apply_mpris_command(MprisCommand::SetVolume(40.0));
    assert_eq!(state.active_status().unwrap().volume, 40.0);
    state.apply_mpris_command(MprisCommand::SetSpeed(1.25));
    assert_eq!(state.active_status().unwrap().speed, 1.25);
    state.apply_mpris_command(MprisCommand::Pause);
    assert!(state.active_status().unwrap().pause);
    state.apply_mpris_command(MprisCommand::Play);
    assert!(!state.active_status().unwrap().pause);
    state.apply_mpris_command(MprisCommand::SeekOffset(5_000_000));
    assert!((state.active_status().unwrap().time_pos.unwrap() - 5.0).abs() < 1e-9);
    state.apply_mpris_command(MprisCommand::SetPosition(7_000_000));
    assert!((state.active_status().unwrap().time_pos.unwrap() - 7.0).abs() < 1e-9);
    state.apply_mpris_command(MprisCommand::Next);
    assert_eq!(state.active_status().unwrap().playlist.len(), 1);
    state.apply_mpris_command(MprisCommand::OpenUri(format!("file://{b}")));
    settle_media_loads(&mut state);
    assert_eq!(state.active_status().unwrap().title, "b");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sole_tiled_media_window_squares_corners_and_updates_on_poll() {
    struct SharedHypr(std::rc::Rc<std::cell::RefCell<Vec<tinshell_app::HyprClient>>>);
    impl tinshell_app::HyprlandBridge for SharedHypr {
        fn eval(&mut self, _code: &str) -> Result<(), String> {
            Ok(())
        }
        fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
            Ok(self.0.borrow().clone())
        }
        fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
            Ok(())
        }
    }

    let dir = scratch("app", "square-corners");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    let title = state.window_state(id).unwrap().spec.title().to_string();
    let class = state
        .env
        .identity
        .app_id(tinshell_window::WindowAppId::Media);
    let own = tinshell_app::HyprClient {
        address: "0x1".into(),
        class,
        title,
        at: vec![0.0, 0.0],
        size: vec![670.0, 380.0],
        workspace: Some(tinshell_app::HyprWorkspace {
            id: Some(1.0),
            name: Some("1".into()),
        }),
        floating: false,
    };
    let clients = std::rc::Rc::new(std::cell::RefCell::new(vec![own.clone()]));
    state.set_hyprland(Box::new(SharedHypr(std::rc::Rc::clone(&clients))));
    let before = state.render_fingerprint();
    state.tick(250.0);
    assert!(state.placement.is_sole_tiled(&key));
    assert_ne!(state.render_fingerprint(), before);
    let square = state.render_window(&key, 670, 380, 1.0).unwrap();
    let corner_alpha = |surface: &ImageSurface| {
        let mut alpha = 0;
        let _ = surface.with_data(|data| alpha = data[3]);
        alpha
    };
    assert!(corner_alpha(&square) >= 100);

    let mut peer = own;
    peer.address = "0x2".into();
    peer.class = "other.app".into();
    peer.title = "peer".into();
    clients.borrow_mut().push(peer);
    let poll = state.placement.poll_deadline().unwrap() as f64;
    let before = state.render_fingerprint();
    state.tick(poll);
    assert!(!state.placement.is_sole_tiled(&key));
    assert_ne!(state.render_fingerprint(), before);
    let rounded = state.render_window(&key, 670, 380, 1.0).unwrap();
    assert!(corner_alpha(&rounded) < corner_alpha(&square));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closing_the_last_window_signals_unload_and_windows_render() {
    let dir = scratch("app", "window-app");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let bindings = state.window_bindings();
    assert_eq!(bindings.len(), 1);
    let key = bindings[0].key.clone();
    let surface = state.render_window(&key, 670, 380, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (670, 380));
    assert!(state.close_active());
    assert!(state.take_unload_request());
    assert!(!state.take_unload_request());
    let _ = std::fs::remove_dir_all(dir);
}

fn window_pointer(kind: PointerKind, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

fn window_pointer_serial(kind: PointerKind, x: f64, y: f64, serial: u32) -> WindowEvent {
    WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: Some(serial),
    }
}

fn window_drop(paths: Vec<String>) -> WindowEvent {
    WindowEvent::DndDrop {
        window: tinshell_app::WindowId(1),
        x: 0.0,
        y: 0.0,
        paths,
        action: tinshell_app::DragAction::Copy,
    }
}

fn center(rect: tinshell_draw::Rect) -> (f64, f64) {
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn pointer_hover_clicks_zoom_filename_and_scrub_transport() {
    let dir = scratch("app", "pointer");
    let image = photo(&dir);
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let viewer_id = state.active_window_id().unwrap();
    let viewer_key = format!("media-{viewer_id}");
    let layout = state.layout_for(viewer_id).unwrap();
    let zoom = layout.zoom.unwrap();
    let (zx, zy) = center(zoom);
    state.window_event(&viewer_key, &window_pointer(PointerKind::Motion, zx, zy));
    assert!(state.window_state(viewer_id).unwrap().hover_zoom);
    state.window_event(
        &viewer_key,
        &window_pointer(PointerKind::Press(0x110), zx, zy),
    );
    state.window_event(
        &viewer_key,
        &window_pointer(PointerKind::Release(0x110), zx, zy),
    );
    assert_eq!(state.window_state(viewer_id).unwrap().zoom_label(), "100%");
    state.window_event(&viewer_key, &window_pointer(PointerKind::Leave, 0.0, 0.0));
    assert!(!state.window_state(viewer_id).unwrap().hover_zoom);

    let name = state.layout_for(viewer_id).unwrap().name.unwrap();
    let (nx, ny) = center(name);
    state.window_event(&viewer_key, &window_pointer(PointerKind::Motion, nx, ny));
    assert!(state.window_state(viewer_id).unwrap().hover_name);
    state.window_event(&viewer_key, &window_pointer(PointerKind::Leave, 0.0, 0.0));
    assert!(!state.window_state(viewer_id).unwrap().hover_name);

    state.open_path(Some(&track)).unwrap();
    let audio_id = state.active_window_id().unwrap();
    let audio_key = format!("media-{audio_id}");
    state.window_state_mut(audio_id).unwrap().duration = Some(60.0);
    state.window_state_mut(audio_id).unwrap().controls.visible = true;
    let layout = state.layout_for(audio_id).unwrap();
    let seek = layout.seek.unwrap();
    let y = seek.y + seek.height / 2.0;
    let x = seek.x + seek.width * 0.25;
    state.window_event(&audio_key, &window_pointer(PointerKind::Press(0x110), x, y));
    assert!(state.window_state(audio_id).unwrap().scrubbing);
    state.window_event(
        &audio_key,
        &window_pointer(PointerKind::Motion, seek.x + seek.width * 0.75, y),
    );
    state.window_event(
        &audio_key,
        &window_pointer(PointerKind::Release(0x110), seek.x + seek.width * 0.75, y),
    );
    assert!(!state.window_state(audio_id).unwrap().scrubbing);
    let position = state.active_status().unwrap().time_pos.unwrap();
    assert!((position - 45.0).abs() < 2.0, "position was {position}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn playing_video_schedules_frame_pump_deadline() {
    let dir = scratch("app", "video-deadline");
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    state.window_state_mut(id).unwrap().hide_controls();
    state.now_ms = 100.0;
    assert!(state.next_deadline_ms().unwrap() > 116);
    state
        .window_state_mut(id)
        .unwrap()
        .apply_video_frame(Some(crate::pipeline::Frame::solid(2, 2, [1, 2, 3, 255])));
    assert_eq!(state.next_deadline_ms(), Some(116));
    state.transport_pause();
    assert!(state.next_deadline_ms().unwrap() > 116);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_hook_ticks_controls_and_pipeline_only_when_windows_exist() {
    let dir = scratch("app", "hook");
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    state.window_state_mut(id).unwrap().controls.visible = true;
    state.window_state_mut(id).unwrap().controls.opacity = 1.0;
    state
        .window_state_mut(id)
        .unwrap()
        .controls
        .hide_deadline_ms = Some(0.0);
    let mut service = state.service().unwrap();
    assert_eq!(service.state.now_ms, 0.0);
    std::thread::sleep(std::time::Duration::from_millis(15));
    let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
    assert!(service.state.now_ms > 0.0);
    assert!(
        service.state.window_state(id).unwrap().controls.opacity < 1.0
            || service
                .state
                .window_state(id)
                .unwrap()
                .controls
                .hide_deadline_ms
                .is_none()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn render_fingerprint_and_deadline_advance_with_controls_fade() {
    let dir = scratch("app", "fingerprint");
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    let mut service = state.service().unwrap();
    let now = service.runtime.now_ms() as f64;
    service.state.now_ms = now;
    service
        .state
        .window_state_mut(id)
        .unwrap()
        .show_controls(now, 60.0);
    assert!(service.state.next_deadline_ms().is_some());
    let first = service.state.render_fingerprint();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut changed = false;
    let mut clock = std::time::Instant::now();
    while clock < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = service
            .poll(Some(std::time::Duration::from_millis(1)))
            .unwrap();
        if service.state.render_fingerprint() != first {
            changed = true;
            break;
        }
        clock = std::time::Instant::now();
    }
    assert!(
        changed,
        "controls fade did not change the render fingerprint"
    );
    assert!(service.state.next_deadline_ms().is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn animated_viewer_render_skips_static_still_decode_cache() {
    let dir = scratch("app", "animated-viewer-cache");
    let path = dir.join("loop.gif");
    std::fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
    let path_s = path.to_string_lossy().into_owned();
    let mut state = app(&dir);
    state.open_path(Some(&path_s)).unwrap();
    let id = state.active_window_id().unwrap();
    assert!(state.window_state(id).unwrap().animation.is_some());
    assert_eq!(state.window_state(id).unwrap().img_w, 2);
    assert_eq!(state.window_state(id).unwrap().img_h, 1);
    assert!(state.still_cache.get(&path_s).is_none());
    let key = format!("media-{id}");
    let _ = state.render_window(&key, 670, 380, 1.0).unwrap();
    assert!(state.still_cache.get(&path_s).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn animated_frame_advance_changes_fingerprint_and_deadline() {
    let dir = scratch("app", "animated-fp");
    let path = dir.join("loop.gif");
    std::fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
    let mut state = app(&dir);
    state.open_path(Some(&path.to_string_lossy())).unwrap();
    let id = state.active_window_id().unwrap();
    let first_frames = state.window_state(id).unwrap().animation_frames();
    assert!(state.next_deadline_ms().is_some());
    let first = state.render_fingerprint();
    let mut service = state.service().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut advanced = false;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let _ = service
            .poll(Some(std::time::Duration::from_millis(1)))
            .unwrap();
        let frames = service.state.window_state(id).unwrap().animation_frames();
        if frames > first_frames && service.state.render_fingerprint() != first {
            advanced = true;
            break;
        }
    }
    assert!(advanced, "animation frames did not advance the fingerprint");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn neighbour_preload_schedules_after_delay_and_follows_ring_steps() {
    let dir = scratch("app", "preload");
    let mut paths = Vec::new();
    for name in ["a.png", "b.png", "c.png"] {
        let path = dir.join(name);
        std::fs::write(&path, png_bytes()).unwrap();
        paths.push(path.to_string_lossy().into_owned());
    }
    let mut state = app(&dir);
    assert!(state.ring_path(&paths[0]));
    let id = state.active_window_id().unwrap();
    state.now_ms = 0.0;
    state.tick(100.0);
    assert!(state.still_cache.get(&paths[1]).is_none());
    state.tick(160.0);
    assert!(state.still_cache.get(&paths[1]).is_some());
    state.step_active_viewer(1);
    assert_eq!(state.window_state(id).unwrap().path, paths[1]);
    state.tick(320.0);
    assert!(state.still_cache.get(&paths[2]).is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn touch_scrub_updates_position_and_cancel_restores_rate() {
    let dir = scratch("app", "touch");
    let track = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    state.window_state_mut(id).unwrap().duration = Some(60.0);
    state.window_state_mut(id).unwrap().controls.visible = true;
    state.windows[0].pipeline.set_speed(1.5);
    let layout = state.layout_for(id).unwrap();
    let seek = layout.seek.unwrap();
    let touch = |phase: TouchPhase, x: f64, y: f64| WindowEvent::Touch {
        window: tinshell_app::WindowId(1),
        phase,
        id: 1,
        x,
        y,
    };
    let y = seek.y + seek.height / 2.0;
    state.window_event(
        &key,
        &touch(TouchPhase::Down, seek.x + seek.width * 0.25, y),
    );
    assert!(state.window_state(id).unwrap().scrubbing);
    state.window_event(
        &key,
        &touch(
            TouchPhase::Motion,
            seek.x + seek.width * 0.75,
            seek.y - 40.0,
        ),
    );
    assert!(state.windows[0].pipeline.status().speed < 1.5);
    state.window_event(
        &key,
        &touch(
            TouchPhase::Cancel,
            seek.x + seek.width * 0.75,
            seek.y - 40.0,
        ),
    );
    assert!(!state.window_state(id).unwrap().scrubbing);
    assert!((state.windows[0].pipeline.status().speed - 1.5).abs() < 1e-6);
    assert!(!state.window_state(id).unwrap().hover_name);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn refresh_view_marks_the_render_fingerprint_current() {
    let dir = scratch("app", "refresh-view");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let before = state.render_fingerprint();
    state.refresh_view();
    assert_ne!(state.render_fingerprint(), before);
    let _ = std::fs::remove_dir_all(dir);
}

struct DbusFixture {
    child: std::process::Child,
    _dir: ShortTempDir,
    address: String,
}

impl Drop for DbusFixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_dbus_fixture(name: &str) -> DbusFixture {
    use std::process::{Command, Stdio};
    let dir = ShortTempDir::new(name);
    let sock = dir.join("bus.sock");
    let address = format!("unix:path={}", sock.display());
    let stderr_path = dir.join("dbus.stderr");
    let stderr = std::fs::File::create(&stderr_path).unwrap();
    let mut child = Command::new("dbus-daemon")
        .args([
            "--session",
            "--nofork",
            "--print-address=1",
            "--nopidfile",
            &format!("--address={address}"),
        ])
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("private dbus-daemon starts");
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line.trim().to_string());
    });
    let printed = receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_default();
    if !printed.starts_with("unix:path=") {
        let _ = child.kill();
        let _ = child.wait();
        let detail = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        drop(dir);
        panic!(
            "private dbus-daemon did not report an address (stderr: {})",
            detail.trim()
        );
    }
    DbusFixture {
        child,
        _dir: dir,
        address: printed,
    }
}

#[derive(Clone)]
enum FakePortalResponse {
    Selected(String),
    Cancelled,
    Code(u32),
}

fn start_fake_portal_response(
    address: String,
    response: FakePortalResponse,
    release: Option<mpsc::Receiver<()>>,
    opens: Option<Arc<std::sync::atomic::AtomicUsize>>,
) -> mpsc::Receiver<()> {
    use tinshell_services::dbus::{
        DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_SENDER, Message, SessionBus,
        TYPE_METHOD_CALL,
    };
    let (ready, ready_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bus = SessionBus::connect_address(&address).unwrap();
        bus.request_name(tinshell_services::portal::PORTAL_BUS)
            .unwrap();
        let _ = ready.send(());
        loop {
            let message = match bus.read_message() {
                Ok(Some(message)) => message,
                Ok(None) => continue,
                Err(_) => break,
            };
            if message.msg_type != TYPE_METHOD_CALL
                || message.header_string(HEADER_MEMBER) != Some("OpenFile")
            {
                continue;
            }
            if let Some(opens) = &opens {
                opens.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            assert_eq!(message.body_signature, "ssa{sv}");
            let sender = message
                .header_string(HEADER_SENDER)
                .unwrap_or_default()
                .to_string();
            let values = message.body_values().unwrap();
            assert_eq!(values.len(), 3);
            let token = match values.get(2) {
                Some(DbusValue::Dict(entries)) => entries
                    .iter()
                    .find_map(|(key, value)| match (key, value) {
                        (DbusValue::String(key), DbusValue::Variant(_, inner))
                            if key == "handle_token" =>
                        {
                            match inner.as_ref() {
                                DbusValue::String(token) => Some(token.clone()),
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let request = tinshell_services::portal::request_path(&sender, &token);
            let serial = bus.allocate_serial();
            let reply = Message::method_return(
                serial,
                message.serial,
                "o",
                &[DbusValue::ObjectPath(request.clone())],
            )
            .unwrap()
            .set_header(HEADER_DESTINATION, DbusValue::String(sender));
            bus.write_message(&reply).unwrap();
            if let Some(release) = &release {
                let _ = release.recv_timeout(std::time::Duration::from_secs(5));
            }
            let (code, results) = match &response {
                FakePortalResponse::Selected(uri) => (
                    0,
                    DbusValue::Dict(vec![(
                        DbusValue::String("uris".to_string()),
                        DbusValue::Variant(
                            "as".to_string(),
                            Box::new(DbusValue::Array(vec![DbusValue::String(uri.clone())])),
                        ),
                    )]),
                ),
                FakePortalResponse::Cancelled => (1, DbusValue::Dict(Vec::new())),
                FakePortalResponse::Code(code) => (*code, DbusValue::Dict(Vec::new())),
            };
            let signal = Message::signal_message(
                bus.allocate_serial(),
                &request,
                tinshell_services::portal::REQUEST_IFACE,
                "Response",
                "ua{sv}",
                &[DbusValue::UInt32(code), results],
            )
            .unwrap();
            bus.write_message(&signal).unwrap();
            break;
        }
    });
    ready_rx
}

fn start_fake_portal_until_close(
    address: String,
    opened: mpsc::Sender<String>,
    closed: mpsc::Sender<String>,
) -> mpsc::Receiver<()> {
    use tinshell_services::dbus::{
        DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER, Message,
        SessionBus, TYPE_METHOD_CALL,
    };
    let (ready, ready_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bus = SessionBus::connect_address(&address).unwrap();
        bus.request_name(tinshell_services::portal::PORTAL_BUS)
            .unwrap();
        let _ = ready.send(());
        loop {
            let message = match bus.read_message() {
                Ok(Some(message)) => message,
                Ok(None) => continue,
                Err(_) => break,
            };
            if message.msg_type != TYPE_METHOD_CALL {
                continue;
            }
            let member = message
                .header_string(HEADER_MEMBER)
                .unwrap_or_default()
                .to_string();
            if member == "OpenFile" {
                let sender = message
                    .header_string(HEADER_SENDER)
                    .unwrap_or_default()
                    .to_string();
                let values = message.body_values().unwrap();
                let token = match values.get(2) {
                    Some(DbusValue::Dict(entries)) => entries
                        .iter()
                        .find_map(|(key, value)| match (key, value) {
                            (DbusValue::String(key), DbusValue::Variant(_, inner))
                                if key == "handle_token" =>
                            {
                                match inner.as_ref() {
                                    DbusValue::String(token) => Some(token.clone()),
                                    _ => None,
                                }
                            }
                            _ => None,
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                let request_path = tinshell_services::portal::request_path(&sender, &token);
                let reply = Message::method_return(
                    bus.allocate_serial(),
                    message.serial,
                    "o",
                    &[DbusValue::ObjectPath(request_path.clone())],
                )
                .unwrap()
                .set_header(HEADER_DESTINATION, DbusValue::String(sender));
                bus.write_message(&reply).unwrap();
                let _ = opened.send(request_path);
                continue;
            }
            if member == "Close" {
                let path = message
                    .header_string(HEADER_PATH)
                    .unwrap_or_default()
                    .to_string();
                let _ = closed.send(path);
                break;
            }
        }
    });
    ready_rx
}

fn wait_for_picker_load(state: &mut MediaApp, id: usize, done: impl Fn(&MediaWindowState) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done(state.window_state(id).unwrap()) && std::time::Instant::now() < deadline {
        state.tick(state.now_ms + 20.0);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn click_footer(state: &mut MediaApp, id: usize) {
    let key = format!("media-{id}");
    let name = state.layout_for(id).unwrap().name.unwrap();
    let (x, y) = center(name);
    state.window_event(&key, &window_pointer(PointerKind::Press(0x110), x, y));
    state.window_event(&key, &window_pointer(PointerKind::Release(0x110), x, y));
}

#[test]
fn empty_footer_click_opens_portal_and_loads_the_picked_file() {
    let dir = scratch("app", "portal-pick");
    let image = photo(&dir);
    let daemon = start_dbus_fixture("picker");
    let ready = start_fake_portal_response(
        daemon.address.clone(),
        FakePortalResponse::Selected(format!("file://{image}")),
        None,
        None,
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut state = app(&dir);
    state.set_picker_bus_address(Some(daemon.address.clone()));
    state.open_path(None).unwrap();
    let id = state.active_window_id().unwrap();
    assert!(state.window_state(id).unwrap().empty);
    let key = format!("media-{id}");
    state.window_event(
        &key,
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 670,
            height: 380,
        },
    );
    assert!(
        state.pickers.is_empty(),
        "configure must not open the chooser"
    );
    click_footer(&mut state, id);
    assert_eq!(state.pickers.len(), 1);
    wait_for_picker_load(&mut state, id, |window| !window.empty && !window.loading);
    assert!(
        !state.window_state(id).unwrap().empty,
        "picked file never loaded"
    );
    assert_eq!(state.window_state(id).unwrap().path, image);
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Viewer
    );
    drop(daemon);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loaded_footer_click_replaces_the_file_and_ignores_duplicate_clicks() {
    let dir = scratch("app", "portal-replace");
    let first = photo(&dir);
    let second = dir.join("second.png");
    std::fs::write(&second, png_bytes()).unwrap();
    let daemon = start_dbus_fixture("picker-replace");
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (release, release_rx) = mpsc::channel();
    let ready = start_fake_portal_response(
        daemon.address.clone(),
        FakePortalResponse::Selected(format!("file://{}", second.display())),
        Some(release_rx),
        Some(Arc::clone(&opens)),
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    static FOCUSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    FOCUSED.store(0, std::sync::atomic::Ordering::Relaxed);
    let mut state = app(&dir);
    state.set_picker_bus_address(Some(daemon.address.clone()));
    state.picker_focus = Box::new(|prompt| {
        assert_eq!(prompt.title(), "Open media");
        FOCUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    });
    state.open_path(Some(&first)).unwrap();
    let id = state.active_window_id().unwrap();
    assert_eq!(state.window_state(id).unwrap().path, first);
    click_footer(&mut state, id);
    click_footer(&mut state, id);
    assert_eq!(
        state.pickers.len(),
        1,
        "duplicate clicks must not spawn twice"
    );
    assert_eq!(
        FOCUSED.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "second footer click focuses the open chooser"
    );
    state.window_event(
        &format!("media-{id}"),
        &WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(u32::from('x')),
            utf8: Some("x".to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
    );
    assert_eq!(state.window_state(id).unwrap().path, first);
    release.send(()).unwrap();
    wait_for_picker_load(&mut state, id, |window| {
        window.path == second && !window.loading
    });
    assert_eq!(state.window_state(id).unwrap().path, second);
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Viewer
    );
    assert_eq!(opens.load(std::sync::atomic::Ordering::Relaxed), 1);
    drop(daemon);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn empty_window_first_frame_is_static_with_no_app_fade_or_delay() {
    let dir = scratch("app", "first-frame-empty");
    let mut state = app(&dir);
    state.new_surface_deferred(None).unwrap();
    let bindings = state.window_bindings();
    assert_eq!(bindings.len(), 1, "window exists before any tick");
    let key = bindings[0].key.clone();
    let id = state.active_window_id().unwrap();
    let window = state.window_state(id).unwrap();
    assert!(window.empty);
    assert!(!window.loading);
    assert!(!window.controls.visible);
    let first = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
    let visible = first.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
    assert!(
        visible > first.len() / 8,
        "first frame paints its card and footer"
    );
    state.tick(16.0);
    let later = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
    assert_eq!(
        first, later,
        "empty media first frame must not ramp opacity or delay behind a reveal fade"
    );
    state.tick(100.0);
    let settled = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
    assert_eq!(first, settled);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loading_window_placeholder_presents_on_the_first_frame_without_delay() {
    let dir = scratch("app", "first-frame-loading");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.new_surface_deferred(Some(&image)).unwrap();
    let bindings = state.window_bindings();
    assert_eq!(bindings.len(), 1);
    let key = bindings[0].key.clone();
    let id = state.active_window_id().unwrap();
    assert!(state.window_state(id).unwrap().loading);
    assert!(state.has_pending_loads());
    let first = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
    let visible = first.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
    assert!(
        visible > first.len() / 8,
        "loading placeholder paints on the first frame"
    );
    settle_media_loads(&mut state);
    assert!(!state.window_state(id).unwrap().loading);
    let loaded = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
    assert_ne!(first, loaded, "prepared still replaces the placeholder");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn second_media_window_footer_click_focuses_the_existing_chooser() {
    let dir = scratch("app", "portal-focus-second");
    let first = photo(&dir);
    let daemon = start_dbus_fixture("picker-focus-second");
    let (release, release_rx) = mpsc::channel();
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ready = start_fake_portal_response(
        daemon.address.clone(),
        FakePortalResponse::Selected(format!("file://{first}")),
        Some(release_rx),
        Some(Arc::clone(&opens)),
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    static FOCUSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    FOCUSED.store(0, std::sync::atomic::Ordering::Relaxed);
    let mut state = app(&dir);
    state.set_picker_bus_address(Some(daemon.address.clone()));
    state.picker_focus = Box::new(|prompt| {
        assert_eq!(prompt.title(), "Open media");
        FOCUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    });
    state.open_path(None).unwrap();
    let first_id = state.active_window_id().unwrap();
    state.new_surface_deferred(None).unwrap();
    let second_id = state.active_window_id().unwrap();
    assert_ne!(first_id, second_id);
    click_footer(&mut state, first_id);
    assert_eq!(state.pickers.len(), 1);
    click_footer(&mut state, second_id);
    assert_eq!(
        state.pickers.len(),
        1,
        "another media footer reuses the open chooser"
    );
    assert_eq!(
        FOCUSED.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "the existing chooser is focused instead of duplicated"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while opens.load(std::sync::atomic::Ordering::Relaxed) == 0
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        opens.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "second trigger sends no duplicate chooser request"
    );
    release.send(()).unwrap();
    wait_for_picker_load(&mut state, first_id, |window| {
        window.path == first && !window.loading
    });
    assert_eq!(state.window_state(first_id).unwrap().path, first);
    assert!(state.window_state(second_id).unwrap().empty);
    drop(daemon);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closing_media_window_closes_the_portal_chooser_request() {
    let dir = scratch("app", "portal-close-parent");
    let daemon = start_dbus_fixture("picker-close-parent");
    let (opened_tx, opened_rx) = mpsc::channel();
    let (closed_tx, closed_rx) = mpsc::channel();
    let ready = start_fake_portal_until_close(daemon.address.clone(), opened_tx, closed_tx);
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut state = app(&dir);
    state.set_picker_bus_address(Some(daemon.address.clone()));
    state.open_path(None).unwrap();
    let id = state.active_window_id().unwrap();
    click_footer(&mut state, id);
    let request_path = opened_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("portal chooser request opened");
    assert_eq!(state.pickers.len(), 1);
    state.window_event(
        &format!("media-{id}"),
        &WindowEvent::Close(tinshell_app::WindowId(1)),
    );
    let closed_path = closed_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("closing the media window sends portal Request.Close");
    assert_eq!(closed_path, request_path);
    drop(daemon);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn portal_cancel_and_failure_leave_window_state_unchanged() {
    let dir = scratch("app", "portal-cancel");
    let image = photo(&dir);
    for (index, response) in [FakePortalResponse::Cancelled, FakePortalResponse::Code(2)]
        .into_iter()
        .enumerate()
    {
        let daemon = start_dbus_fixture(&format!("picker-fail-{index}"));
        let ready = start_fake_portal_response(daemon.address.clone(), response, None, None);
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut state = app(&dir);
        state.set_picker_bus_address(Some(daemon.address.clone()));
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        click_footer(&mut state, id);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !state.pickers.is_empty() && std::time::Instant::now() < deadline {
            state.tick(state.now_ms + 20.0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.pickers.is_empty());
        assert_eq!(state.window_state(id).unwrap().path, image);
        assert!(!state.window_state(id).unwrap().loading);
        drop(daemon);
    }
    let mut state = app(&dir);
    state.set_picker_bus_address(Some("unix:path=/tmp/tinshell-no-such-bus".to_string()));
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    click_footer(&mut state, id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !state.pickers.is_empty() && std::time::Instant::now() < deadline {
        state.tick(state.now_ms + 20.0);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(state.window_state(id).unwrap().path, image);
    assert!(!state.window_state(id).unwrap().loading);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn non_media_picker_selection_is_refused_without_changing_state() {
    let dir = scratch("app", "portal-nonmedia");
    let image = photo(&dir);
    let note = dir.join("notes.txt");
    std::fs::write(&note, b"not media").unwrap();
    let daemon = start_dbus_fixture("picker-nonmedia");
    let ready = start_fake_portal_response(
        daemon.address.clone(),
        FakePortalResponse::Selected(format!("file://{}", note.display())),
        None,
        None,
    );
    ready
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut state = app(&dir);
    state.set_picker_bus_address(Some(daemon.address.clone()));
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    click_footer(&mut state, id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !state.pickers.is_empty() && std::time::Instant::now() < deadline {
        state.tick(state.now_ms + 20.0);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(state.pickers.is_empty());
    assert_eq!(state.window_state(id).unwrap().path, image);
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Viewer
    );
    drop(daemon);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn external_preview_store_change_updates_settings_and_render_fingerprint() {
    let dir = scratch("app", "preview-sync");
    let state = app(&dir);
    let before = state.render_fingerprint();
    let mut external = PreviewStore::for_paths(&state.env.paths);
    external.set_width(340);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while state.preview_settings().width != 340 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(state.preview_settings().width, 340);
    assert_ne!(state.render_fingerprint(), before);
    let _ = std::fs::remove_dir_all(dir);
}

struct RecordingHypr {
    eval: Rc<RefCell<Vec<String>>>,
    dispatches: Rc<RefCell<Vec<String>>>,
}

impl tinshell_app::HyprlandBridge for RecordingHypr {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        self.eval.borrow_mut().push(code.to_string());
        Ok(())
    }

    fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
        Ok(Vec::new())
    }

    fn dispatch(&mut self, lua: &str) -> Result<(), String> {
        self.dispatches.borrow_mut().push(lua.to_string());
        Ok(())
    }
}

#[test]
fn media_window_session_round_trip_restores_paused_at_saved_position() {
    let dir = scratch("app", "restore-roundtrip");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let photo1 = dir.join("one.png");
    let photo2 = dir.join("two.png");
    std::fs::write(&photo1, png_bytes()).unwrap();
    std::fs::write(&photo2, png_bytes()).unwrap();
    let photo1_s = photo1.to_string_lossy().into_owned();
    let photo2_s = photo2.to_string_lossy().into_owned();

    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.append_to_active(&b).unwrap();
    state.pipeline_set_volume(42.0);
    state.active_pipeline_mut().unwrap().toggle_mute();
    state.active_pipeline_mut().unwrap().set_speed(1.5);
    state.active_pipeline_mut().unwrap().seek_seconds(12.5);
    state.pump();
    state.transport_pause();
    state.set_active_zoom(crate::zoom::ZoomAction::Actual);
    let transport_id = state.active_window_id().unwrap();

    state.new_surface(Some(&photo2_s)).unwrap();
    let viewer_id = state.active_window_id().unwrap();
    assert_ne!(transport_id, viewer_id);
    assert!(state.ring_path(&photo2_s));
    assert!(state.handle_key(Key::Right, Modifiers::default()));
    state.set_active_zoom(crate::zoom::ZoomAction::Actual);
    assert_eq!(
        state.window_state(viewer_id).unwrap().path,
        photo1_s,
        "viewer ring stepped to the first still"
    );

    state.tick(250.0);
    assert_eq!(state.state.session().windows.len(), 2);
    state.unmount_lazy();

    let mut restored = app(&dir);
    assert!(restored.restore_signal());
    restored.mount_lazy().unwrap();
    assert_eq!(restored.window_ids(), vec![transport_id, viewer_id]);
    assert!(
        restored.has_pending_loads(),
        "restore workers are deferred until the host ticks"
    );
    assert!(restored.window_state(transport_id).unwrap().loading);
    assert!(restored.window_state(viewer_id).unwrap().loading);
    let bindings = restored.window_bindings();
    assert_eq!(
        bindings
            .iter()
            .map(|binding| binding.key.as_str())
            .collect::<Vec<_>>(),
        vec!["media-1", "media-2"]
    );
    assert_eq!(
        restored.window_state(transport_id).unwrap().spec.title(),
        "media"
    );
    assert_eq!(
        restored.window_state(viewer_id).unwrap().spec.title(),
        "media-2"
    );

    let transport = restored.window_state(transport_id).unwrap();
    assert_eq!(transport.mode, MediaWindowMode::Transport);
    assert_eq!(transport.path, b);
    assert_eq!(transport.zoom, crate::zoom::Zoom::Scaled(1.0));
    assert!((transport.time_pos.unwrap() - 12.5).abs() < 1e-6);
    let window = restored
        .windows
        .iter()
        .find(|window| window.id == transport_id)
        .unwrap();
    let status = window.pipeline.status();
    assert!(!window.pipeline.is_playing());
    assert!(status.pause);
    assert!((status.time_pos.unwrap() - 12.5).abs() < 1e-6);
    assert!((status.volume - 42.0).abs() < 1e-6);
    assert!(status.mute);
    assert!((status.speed - 1.5).abs() < 1e-6);
    assert_eq!(window.pipeline.playlist_position(), 1);
    let playlist = window.pipeline.playlist();
    assert_eq!(
        playlist
            .iter()
            .map(|entry| entry.filename.as_str())
            .collect::<Vec<_>>(),
        vec![a.as_str(), b.as_str()]
    );
    assert!(playlist[1].current);
    settle_media_loads(&mut restored);
    assert!(!restored.window_state(transport_id).unwrap().loading);
    assert!(!restored.window_state(viewer_id).unwrap().loading);
    let status = restored
        .windows
        .iter()
        .find(|window| window.id == transport_id)
        .unwrap()
        .pipeline
        .status();
    assert!((status.time_pos.unwrap() - 12.5).abs() < 1e-6);
    assert!(status.pause);

    let viewer = restored.window_state(viewer_id).unwrap();
    assert_eq!(viewer.mode, MediaWindowMode::Viewer);
    assert_eq!(viewer.path, photo1_s);
    assert_eq!(viewer.ring.len(), 2);
    assert_eq!(viewer.ring_index, 0);
    assert_eq!(viewer.ring_path.as_deref(), Some(photo2_s.as_str()));
    assert_eq!(viewer.zoom, crate::zoom::Zoom::Scaled(1.0));

    restored.tick(1000.0);
    restored.tick(2000.0);
    let window = restored
        .windows
        .iter()
        .find(|window| window.id == transport_id)
        .unwrap();
    assert!(!window.pipeline.is_playing(), "restore never auto-plays");
    assert!(window.pipeline.status().pause);
    assert!((window.pipeline.status().time_pos.unwrap() - 12.5).abs() < 1e-6);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn animated_viewer_restores_its_saved_frame_index() {
    let dir = scratch("app", "restore-animation");
    let path = dir.join("loop.gif");
    std::fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
    let path_s = path.to_string_lossy().into_owned();
    let mut state = app(&dir);
    state.open_path(Some(&path_s)).unwrap();
    let id = state.active_window_id().unwrap();
    assert!(
        state
            .window_state_mut(id)
            .unwrap()
            .animation
            .as_mut()
            .unwrap()
            .seek_index(1)
    );
    state.unmount_lazy();

    let mut restored = app(&dir);
    restored.mount_lazy().unwrap();
    assert!(
        restored.window_state(id).unwrap().loading,
        "GIF frames decode off the host loop"
    );
    assert!(restored.window_state(id).unwrap().animation.is_none());
    settle_media_loads(&mut restored);
    let animation = restored
        .window_state(id)
        .unwrap()
        .animation
        .as_ref()
        .unwrap();
    assert_eq!(animation.current_index(), 1);
    assert_eq!(restored.window_state(id).unwrap().path, path_s);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_is_non_blocking_and_first_media_new_does_not_wait_on_restore_work() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = scratch("app", "restore-nonblocking");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let c = audio(&dir, "c.mp3");
    let photo = photo(&dir);
    let mut seed = app(&dir);
    seed.open_path(Some(&a)).unwrap();
    seed.append_to_active(&b).unwrap();
    seed.pipeline_set_volume(42.0);
    seed.active_pipeline_mut().unwrap().toggle_mute();
    seed.active_pipeline_mut().unwrap().set_speed(1.5);
    seed.active_pipeline_mut().unwrap().seek_seconds(12.5);
    seed.pump();
    seed.transport_pause();
    let transport_id = seed.active_window_id().unwrap();
    seed.new_surface(Some(&photo)).unwrap();
    let viewer_id = seed.active_window_id().unwrap();
    seed.tick(250.0);
    seed.unmount_lazy();

    let created = Arc::new(AtomicUsize::new(0));
    let factory_created = Arc::clone(&created);
    let mut restored = MediaApp::mount_with_factory(
        env(&dir),
        &[],
        Box::new(move || {
            factory_created.fetch_add(1, Ordering::SeqCst);
            Box::new(SimulatedBackend::new(Some(60_000_000_000)))
        }),
    )
    .unwrap();
    restored.set_hyprland(Box::new(NoopHyprland));
    restored.mount_lazy().unwrap();
    assert_eq!(restored.window_count(), 2);
    assert!(restored.has_pending_loads());
    assert_eq!(
        created.load(Ordering::SeqCst),
        0,
        "restore must not initialize playback backends on the host loop"
    );
    assert!(restored.window_state(transport_id).unwrap().loading);
    assert!(restored.window_state(viewer_id).unwrap().loading);
    let transport = restored.window(transport_id).unwrap();
    let status = transport.pipeline.status();
    assert!(!transport.pipeline.is_playing());
    assert!(status.pause);
    assert!((status.time_pos.unwrap() - 12.5).abs() < 1e-6);
    assert!((status.volume - 42.0).abs() < 1e-6);
    assert!(status.mute);
    assert!((status.speed - 1.5).abs() < 1e-6);
    assert_eq!(transport.pipeline.playlist_position(), 1);
    assert_eq!(transport.pipeline.playlist().len(), 2);

    restored.new_surface_deferred(Some(&c)).unwrap();
    assert_eq!(
        restored.window_count(),
        3,
        "first media new opens without waiting for restore work"
    );
    let new_id = restored.window_ids()[2];
    assert_ne!(new_id, transport_id);
    assert_ne!(new_id, viewer_id);
    assert!(restored.window_state(new_id).unwrap().loading);
    assert_eq!(
        created.load(Ordering::SeqCst),
        0,
        "new stays deferred until a host tick applies prepared work"
    );

    settle_media_loads(&mut restored);
    assert_eq!(created.load(Ordering::SeqCst), 2);
    let transport = restored.window(transport_id).unwrap();
    assert!(!transport.pipeline.is_playing());
    assert!(transport.pipeline.status().pause);
    assert!((transport.pipeline.status().time_pos.unwrap() - 12.5).abs() < 1e-6);
    assert!(restored.window_state(viewer_id).unwrap().img_w > 0);
    assert_eq!(restored.window_state(new_id).unwrap().path, c);
    assert_eq!(
        restored.window_state(new_id).unwrap().mode,
        MediaWindowMode::Transport
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn user_close_removes_records_while_unmount_preserves_them() {
    let dir = scratch("app", "close-modes");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let c = audio(&dir, "c.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.new_surface(Some(&b)).unwrap();
    state.new_surface(Some(&c)).unwrap();
    assert_eq!(state.window_ids(), vec![1, 2, 3]);

    state.window_event("media-2", &WindowEvent::Close(tinshell_app::WindowId(1)));
    assert_eq!(state.window_ids(), vec![1, 3]);
    assert_eq!(state.state.session().windows.len(), 2);
    assert!(state.close_active());
    assert_eq!(state.window_ids(), vec![1]);
    assert_eq!(state.state.session().windows.len(), 1);

    state.unmount_lazy();
    assert_eq!(state.state.session().windows.len(), 1);
    let mut restored = app(&dir);
    restored.mount_lazy().unwrap();
    assert_eq!(restored.window_ids(), vec![1]);
    assert_eq!(restored.window_bindings()[0].key, "media-1");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn user_close_records_media_payload_geometry_and_unmount_keeps_stack() {
    let dir = scratch("app", "closed-record");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.append_to_active(&b).unwrap();
    state.pipeline_set_volume(42.0);
    state.active_pipeline_mut().unwrap().toggle_mute();
    state.active_pipeline_mut().unwrap().set_speed(1.5);
    state.active_pipeline_mut().unwrap().seek_seconds(12.5);
    state.pump();
    state.transport_pause();
    let id = state.active_window_id().unwrap();
    let mut geometry = WindowGeometry::new(120.0, 80.0, 670.0, 380.0);
    geometry.workspace_id = Some(4.0);
    geometry.workspace_name = Some("4".into());
    geometry.output_name = Some("eDP-1".into());
    state
        .placement
        .set_geometry(format!("media-{id}"), geometry);
    state.close_active();

    assert_eq!(state.window_count(), 0);
    assert!(state.state.session().windows.is_empty());
    let stack = state.state.closed();
    assert_eq!(stack.len(), 1);
    assert_eq!(stack[0].geometry.workspace_id, Some(4.0));
    assert_eq!(stack[0].geometry.workspace_name.as_deref(), Some("4"));
    assert_eq!(stack[0].geometry.output_name.as_deref(), Some("eDP-1"));
    assert_eq!(stack[0].payload.path, b);
    assert_eq!(stack[0].payload.playlist, vec![a, b]);
    assert_eq!(stack[0].payload.playlist_pos, 1);
    assert!((stack[0].payload.time_pos.unwrap() - 12.5).abs() < 1e-6);
    assert!((stack[0].payload.volume - 42.0).abs() < 1e-6);
    assert!(stack[0].payload.muted);
    assert!((stack[0].payload.speed - 1.5).abs() < 1e-6);
    assert!(stack[0].payload.paused);

    state.unmount_lazy();
    assert_eq!(state.state.closed().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_last_closed_restores_payload_placement_and_focuses_workspace() {
    use tinshell_app::session::{PlacementOutput, PlacementWorkspace};
    let dir = scratch("app", "closed-reopen");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.append_to_active(&b).unwrap();
    state.pipeline_set_volume(35.0);
    state.active_pipeline_mut().unwrap().seek_seconds(8.0);
    state.pump();
    state.transport_pause();
    let id = state.active_window_id().unwrap();
    let mut geometry = WindowGeometry::new(200.0, 100.0, 670.0, 380.0);
    geometry.workspace_id = Some(4.0);
    geometry.workspace_name = Some("4".into());
    geometry.output_name = Some("eDP-1".into());
    state
        .placement
        .set_geometry(format!("media-{id}"), geometry);
    state.set_placement_context(PlacementContext {
        outputs: vec![PlacementOutput {
            name: Some("eDP-1".into()),
            description: Some("builtin".into()),
            x: 0.0,
            y: 0.0,
            w: 1000.0,
            h: 800.0,
            primary: true,
        }],
        workspaces: vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("1".into()),
            },
            PlacementWorkspace {
                id: 4.0,
                name: Some("4".into()),
            },
        ],
        current_workspace: Some(1.0),
    });
    let eval = Rc::new(RefCell::new(Vec::new()));
    let dispatches = Rc::new(RefCell::new(Vec::new()));
    state.set_hyprland(Box::new(RecordingHypr {
        eval: Rc::clone(&eval),
        dispatches: Rc::clone(&dispatches),
    }));
    state.close_active();

    assert!(state.reopen_last_closed(500));
    assert!(state.state.closed().is_empty());
    assert_eq!(state.window_count(), 1);
    let reopened = state.active_window_id().unwrap();
    assert_ne!(reopened, id);
    assert_eq!(state.last_focused, Some(reopened));
    let window = state.window_state(reopened).unwrap();
    assert_eq!(window.path, b);
    assert_eq!(window.mode, MediaWindowMode::Transport);
    assert_eq!(window.spec.title(), "media");
    assert!((window.time_pos.unwrap() - 8.0).abs() < 1e-6);
    assert_eq!(state.active_status().unwrap().title, "b");
    assert!((state.active_status().unwrap().volume - 35.0).abs() < 1e-6);
    assert!((state.active_status().unwrap().time_pos.unwrap() - 8.0).abs() < 1e-6);
    let pipeline = &state.window(reopened).unwrap().pipeline;
    assert!(!pipeline.is_playing());
    assert_eq!(pipeline.playlist().len(), 2);
    assert_eq!(pipeline.playlist()[0].filename, a);
    assert_eq!(pipeline.playlist()[1].filename, b);
    assert!(pipeline.playlist()[1].current);
    assert_eq!(eval.borrow().len(), 1);
    assert!(eval.borrow()[0].contains("workspace = \"4 silent\""));
    assert!(eval.borrow()[0].contains("move = { 200, 100 }"));
    assert!(eval.borrow()[0].contains("size = { 670, 380 }"));
    assert_eq!(
        *dispatches.borrow(),
        vec!["hl.dsp.focus({ workspace = 4 })"]
    );
    let placed = state.placement.geometry("media-2").unwrap();
    assert_eq!(placed.workspace_id, Some(4.0));
    assert_eq!(placed.x, 200.0);
    assert_eq!(placed.y, 100.0);
    settle_media_loads(&mut state);
    let status = state.active_status().unwrap();
    assert!(status.pause);
    assert!((status.time_pos.unwrap() - 8.0).abs() < 1e-6);
    assert!(!state.window(reopened).unwrap().pipeline.is_playing());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_last_restores_playing_window_paused_at_live_saved_position() {
    let dir = scratch("app", "closed-playing");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.append_to_active(&b).unwrap();
    state.pipeline_set_volume(44.0);
    state.active_pipeline_mut().unwrap().toggle_mute();
    state.active_pipeline_mut().unwrap().set_speed(1.25);
    state.active_pipeline_mut().unwrap().seek_seconds(33.5);
    assert!(
        state
            .window(state.active_window_id().unwrap())
            .unwrap()
            .pipeline
            .is_playing()
    );
    state.set_active_zoom(crate::zoom::ZoomAction::Actual);
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    state.window_event(&key, &WindowEvent::Close(tinshell_app::WindowId(1)));
    assert_eq!(state.window_count(), 0);
    let stack = state.state.closed();
    assert_eq!(stack.len(), 1);
    let payload = &stack[0].payload;
    assert_eq!(payload.mode, MediaWindowMode::Transport);
    assert_eq!(payload.path, b);
    assert_eq!(payload.playlist, vec![a.clone(), b.clone()]);
    assert_eq!(payload.playlist_pos, 1);
    assert!((payload.time_pos.unwrap() - 33.5).abs() < 1e-6);
    assert!(!payload.paused, "closed window was playing");
    assert!((payload.volume - 44.0).abs() < 1e-6);
    assert!(payload.muted);
    assert!((payload.speed - 1.25).abs() < 1e-6);
    assert_eq!(payload.zoom, MediaZoomPayload::Scaled { scale: 1.0 });

    assert!(state.reopen_last_closed(750));
    let reopened = state.active_window_id().unwrap();
    assert!(state.window_state(reopened).unwrap().loading);
    settle_media_loads(&mut state);
    let window_state = state.window_state(reopened).unwrap();
    assert!(!window_state.loading);
    assert_eq!(window_state.mode, MediaWindowMode::Transport);
    assert_eq!(window_state.path, b);
    assert_eq!(window_state.zoom, crate::zoom::Zoom::Scaled(1.0));
    assert!((window_state.time_pos.unwrap() - 33.5).abs() < 1e-6);
    let window = state.window(reopened).unwrap();
    let status = window.pipeline.status();
    assert!(!window.pipeline.is_playing(), "reopen must not autoplay");
    assert!(status.pause);
    assert!((status.time_pos.unwrap() - 33.5).abs() < 1e-6);
    assert!((status.volume - 44.0).abs() < 1e-6);
    assert!(status.mute);
    assert!((status.speed - 1.25).abs() < 1e-6);
    assert_eq!(window.pipeline.playlist_position(), 1);
    let playlist = window.pipeline.playlist();
    assert_eq!(
        playlist
            .iter()
            .map(|entry| entry.filename.as_str())
            .collect::<Vec<_>>(),
        vec![a.as_str(), b.as_str()]
    );
    assert!(playlist[1].current);

    state.tick(1500.0);
    let status = state.active_status().unwrap();
    assert!(status.pause);
    assert!((status.time_pos.unwrap() - 33.5).abs() < 1e-6);
    assert!(!state.window(reopened).unwrap().pipeline.is_playing());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn playing_position_refreshes_in_session_snapshot() {
    let dir = scratch("app", "playing-session-position");
    let a = audio(&dir, "a.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.active_pipeline_mut().unwrap().seek_seconds(27.25);
    state.poll_positions();
    state.write_state_now();
    let session = state.state.session();
    let payload = MediaWindowPayload::from_value(&session.windows[0].state).unwrap();
    assert!((payload.time_pos.unwrap() - 27.25).abs() < 1e-6);
    assert!(!payload.paused);
    assert_eq!(payload.playlist, vec![a]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_clamps_missing_output_and_keeps_missing_named_workspace() {
    use tinshell_app::session::{PlacementOutput, PlacementWorkspace};
    let dir = scratch("app", "closed-clamp");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    state
        .window_state_mut(id)
        .unwrap()
        .configure(300.0, 200.0, 1.0);
    let mut geometry = WindowGeometry::new(3000.0, 100.0, 300.0, 200.0);
    geometry.workspace_id = Some(9.0);
    geometry.workspace_name = Some("gone".into());
    geometry.output_name = Some("HDMI-A-9".into());
    state
        .placement
        .set_geometry(format!("media-{id}"), geometry);
    state.set_placement_context(PlacementContext {
        outputs: vec![PlacementOutput {
            name: Some("eDP-1".into()),
            description: Some("builtin".into()),
            x: 0.0,
            y: 0.0,
            w: 1000.0,
            h: 800.0,
            primary: true,
        }],
        workspaces: vec![PlacementWorkspace {
            id: 1.0,
            name: Some("1".into()),
        }],
        current_workspace: Some(1.0),
    });
    let eval = Rc::new(RefCell::new(Vec::new()));
    let dispatches = Rc::new(RefCell::new(Vec::new()));
    state.set_hyprland(Box::new(RecordingHypr {
        eval: Rc::clone(&eval),
        dispatches: Rc::clone(&dispatches),
    }));
    state.close_active();

    assert!(state.reopen_last_closed(0));
    let rule = &eval.borrow()[0];
    assert!(
        rule.contains("workspace = \"9 silent\", move = { 700, 100 }, size = { 300, 200 }"),
        "rule: {rule}"
    );
    assert!(!rule.contains("workspace = \"1 silent\""));
    assert_eq!(
        *dispatches.borrow(),
        vec!["hl.dsp.focus({ workspace = 9 })"]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_skips_missing_closed_windows_and_falls_back_to_blank_window() {
    let dir = scratch("app", "closed-missing");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.close_active();
    state.new_surface(Some(&b)).unwrap();
    state.close_active();
    assert_eq!(state.state.closed().len(), 2);
    std::fs::remove_file(&b).unwrap();

    assert!(state.reopen_last_closed(0));
    assert_eq!(state.window_count(), 1);
    let id = state.active_window_id().unwrap();
    assert_eq!(state.window_state(id).unwrap().path, a);
    assert!(state.state.closed().is_empty());

    assert!(state.close_active());
    std::fs::remove_file(&a).unwrap();
    assert!(!state.reopen_last_closed(0));
    assert_eq!(state.window_count(), 0);
    assert!(state.state.closed().is_empty());
    state.reopen_or_open_window(0).unwrap();
    assert_eq!(state.window_count(), 1);
    let id = state.active_window_id().unwrap();
    assert!(state.window_state(id).unwrap().empty);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_paths_prune_records_and_playlist_entries() {
    let dir = scratch("app", "missing-path");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.append_to_active(&b).unwrap();
    state.new_surface(Some(&image)).unwrap();
    state.unmount_lazy();

    std::fs::remove_file(&a).unwrap();
    std::fs::remove_file(&image).unwrap();
    let mut restored = app(&dir);
    assert!(restored.restore_signal());
    restored.mount_lazy().unwrap();
    assert_eq!(restored.window_count(), 1);
    let id = restored.window_ids()[0];
    let window = restored.window_state(id).unwrap();
    assert_eq!(window.mode, MediaWindowMode::Transport);
    assert_eq!(window.path, b);
    let playlist = restored.windows[0].pipeline.playlist();
    assert_eq!(playlist.len(), 1);
    assert_eq!(playlist[0].filename, b);
    assert!(playlist[0].current);
    assert_eq!(restored.windows[0].pipeline.playlist_position(), 0);
    assert!(restored.windows[0].pipeline.status().pause);
    assert_eq!(restored.state.session().windows.len(), 1);

    std::fs::remove_file(&b).unwrap();
    let mut empty = app(&dir);
    assert!(!empty.restore_signal());
    empty.mount_lazy().unwrap();
    assert_eq!(empty.window_count(), 0);
    assert!(empty.state.session().windows.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_clamps_missing_output_and_workspace_to_fallbacks() {
    use tinshell_app::session::{PlacementOutput, PlacementWorkspace};
    let dir = scratch("app", "restore-clamp");
    let image = photo(&dir);
    let payload = MediaWindowPayload {
        mode: MediaWindowMode::Viewer,
        path: image,
        ring_path: None,
        ring_index: -1,
        playlist: Vec::new(),
        playlist_pos: -1,
        volume: 100.0,
        muted: false,
        speed: 1.0,
        zoom: MediaZoomPayload::Fit,
        animation_frame: None,
        time_pos: None,
        paused: true,
        width: 300.0,
        height: 200.0,
    };
    let mut geometry = WindowGeometry::new(3000.0, 100.0, 300.0, 200.0);
    geometry.workspace_id = Some(9.0);
    geometry.output_name = Some("HDMI-A-9".into());
    let mut session = WindowSession::default();
    session
        .windows
        .push(WindowRecord::new("media-1", "media", geometry).with_state(payload.to_value()));
    let mut seed = app(&dir);
    assert!(seed.state.set_session(&session));
    drop(seed);

    let eval = Rc::new(RefCell::new(Vec::new()));
    let dispatches = Rc::new(RefCell::new(Vec::new()));
    let mut restored = app(&dir);
    restored.set_hyprland(Box::new(RecordingHypr {
        eval: Rc::clone(&eval),
        dispatches: Rc::clone(&dispatches),
    }));
    restored.set_placement_context(PlacementContext {
        outputs: vec![PlacementOutput {
            name: Some("eDP-1".into()),
            description: Some("builtin".into()),
            x: 0.0,
            y: 0.0,
            w: 1000.0,
            h: 800.0,
            primary: true,
        }],
        workspaces: vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("one".into()),
            },
            PlacementWorkspace {
                id: 2.0,
                name: Some("two".into()),
            },
        ],
        current_workspace: Some(2.0),
    });
    restored.mount_lazy().unwrap();
    assert_eq!(restored.window_count(), 1);
    let rules = eval.borrow();
    assert!(
        rules.iter().any(|rule| {
            rule.contains("workspace = \"2 silent\"")
                && rule.contains("move = { 700, 100 }")
                && rule.contains("size = { 300, 200 }")
        }),
        "expected clamped placement rule, got {rules:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_keeps_stable_unique_keys_and_titles() {
    let dir = scratch("app", "restore-titles");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.new_surface(Some(&b)).unwrap();
    assert_eq!(state.window_ids(), vec![1, 2]);
    state.focus_window(1);
    assert!(state.close_active());
    assert_eq!(state.window_ids(), vec![2]);
    state.unmount_lazy();

    let mut restored = app(&dir);
    restored.mount_lazy().unwrap();
    assert_eq!(restored.window_ids(), vec![2]);
    assert_eq!(restored.window_bindings()[0].key, "media-2");
    assert_eq!(restored.window_state(2).unwrap().spec.title(), "media-2");

    restored.new_surface(Some(&image)).unwrap();
    let ids = restored.window_ids();
    assert_eq!(ids.len(), 2);
    let keys: BTreeSet<String> = restored
        .window_bindings()
        .into_iter()
        .map(|binding| binding.key)
        .collect();
    let titles: BTreeSet<String> = ids
        .iter()
        .map(|id| restored.window_state(*id).unwrap().spec.title())
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(titles.len(), 2);
    assert!(keys.contains("media-2"));
    assert!(keys.contains("media-3"));
    assert!(titles.contains("media-2"));
    assert!(titles.contains("media"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pointer_cursor_reports_grab_over_empty_and_loaded_footers() {
    let dir = scratch("app", "footer-cursor");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(None).unwrap();
    let empty_id = state.active_window_id().unwrap();
    let empty_key = format!("media-{empty_id}");
    let footer = state.layout_for(empty_id).unwrap().name.unwrap();
    assert_eq!(
        state.pointer_cursor(
            &empty_key,
            footer.x + footer.width / 2.0,
            footer.y + footer.height / 2.0
        ),
        tinshell_ui::CursorRole::Grab
    );
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    let name = state.layout_for(id).unwrap().name.unwrap();
    assert_eq!(
        state.pointer_cursor(&key, name.x + 4.0, name.y + name.height / 2.0),
        tinshell_ui::CursorRole::Grab
    );
    assert_eq!(
        state.pointer_cursor(&key, 1.0, 1.0),
        tinshell_ui::CursorRole::Default
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_media_replaces_the_target_window_file_and_playlist() {
    let dir = scratch("app", "drop-replace");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    let transport_id = state.active_window_id().unwrap();
    let transport_key = format!("media-{transport_id}");
    state.new_surface(Some(&image)).unwrap();
    let viewer_id = state.active_window_id().unwrap();
    assert_ne!(transport_id, viewer_id);

    state.window_event(&transport_key, &window_drop(vec![b.clone()]));
    settle_media_loads(&mut state);

    assert_eq!(state.window_count(), 2);
    let replaced = state.window_state(transport_id).unwrap();
    assert_eq!(replaced.path, b);
    assert_eq!(replaced.mode, MediaWindowMode::Transport);
    assert_eq!(state.window_state(viewer_id).unwrap().path, image);
    let playlist = state.window(transport_id).unwrap().pipeline.playlist();
    assert_eq!(playlist.len(), 1);
    assert_eq!(playlist[0].filename, b);
    assert!(playlist[0].current);
    assert_eq!(state.active_status().unwrap().title, "b");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_a_still_clears_the_replaced_transport_playlist() {
    let dir = scratch("app", "drop-still");
    let track = audio(&dir, "a.mp3");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    state.window_event(&key, &window_drop(vec![image.clone()]));
    settle_media_loads(&mut state);

    let replaced = state.window_state(id).unwrap();
    assert_eq!(replaced.path, image);
    assert_eq!(replaced.mode, MediaWindowMode::Viewer);
    let window = state.window(id).unwrap();
    assert!(window.pipeline.playlist().is_empty());
    assert_eq!(window.pipeline.title(), "");
    assert_eq!(state.window_count(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn non_media_drops_are_refused_without_changing_state() {
    let dir = scratch("app", "drop-refuse");
    let track = audio(&dir, "a.mp3");
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, b"plain text").unwrap();
    let notes = notes.to_string_lossy().into_owned();
    let missing = dir.join("missing.png").to_string_lossy().into_owned();
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    let before = state.window_state(id).unwrap().path.clone();

    state.window_event(&key, &window_drop(vec![notes.clone()]));
    state.window_event(&key, &window_drop(vec![missing]));
    state.window_event(&key, &window_drop(vec![dir.to_string_lossy().into_owned()]));
    state.window_event(&key, &window_drop(Vec::new()));

    assert_eq!(state.window_state(id).unwrap().path, before);
    assert_eq!(state.window_count(), 1);
    assert_eq!(state.active_status().unwrap().title, "a");
    assert!(!state.drop_paths(None, &[notes]));
    assert_eq!(state.window_count(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_media_with_no_open_window_opens_one() {
    let dir = scratch("app", "drop-open");
    let track = audio(&dir, "dropped.mp3");
    let mut state = app(&dir);
    assert_eq!(state.window_count(), 0);

    state.window_event("media-1", &window_drop(vec![track.clone()]));
    settle_media_loads(&mut state);

    assert_eq!(state.window_count(), 1);
    let id = state.active_window_id().unwrap();
    assert_eq!(state.window_state(id).unwrap().path, track);
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Transport
    );
    assert_eq!(state.active_status().unwrap().title, "dropped");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dragging_out_offers_current_file_uri_and_skips_stream_urls() {
    let dir = scratch("app", "drag-source");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    let x = 10.0;
    let y = 10.0;
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), x, y, 42),
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, x + 16.0, y + 16.0, 42),
    );
    let request = state.take_drag_start().expect("local media starts drag");
    assert_eq!(request.serial, 42);
    assert_eq!(request.paths, vec![image.clone()]);
    assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
    assert_eq!(
        tinshell_app::clipboard::uri_list_payload(&request.paths),
        format!("{}\r\n", tinshell_app::clipboard::file_uri(&image))
    );
    state.window_event(
        &key,
        &WindowEvent::DragSourceFinished {
            window: tinshell_app::WindowId(1),
            action: tinshell_app::DragAction::Copy,
            dropped: true,
        },
    );

    let url = "https://example.com/clip.mp4".to_string();
    state.open_path(Some(&url)).unwrap();
    assert_eq!(state.window_state(id).unwrap().path, url);
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), x, y, 43),
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, x + 16.0, y + 16.0, 43),
    );
    assert!(state.take_drag_start().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deferred_transport_load_shows_placeholder_blocks_interaction_and_becomes_ready() {
    let dir = scratch("app", "deferred-transport");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.new_surface_deferred(Some(&a)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    assert!(state.window_state(id).unwrap().loading);
    assert!(state.window_state(id).unwrap().empty);
    let layout = state.layout_for(id).unwrap();
    assert_eq!(layout.footer, None);
    assert!(media_hit_map(&layout).regions().is_empty());
    let surface = state.render_window(&key, 670, 380, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (670, 380));

    state.window_event(
        &key,
        &window_pointer(PointerKind::Press(0x110), 100.0, 100.0),
    );
    state.window_event(&key, &window_pointer(PointerKind::Motion, 120.0, 120.0));
    state.window_event(&key, &window_drop(vec![b.clone()]));
    assert!(!state.handle_key(Key::Character(' '), Modifiers::default()));
    assert!(!state.handle_scroll(10.0, false));
    assert!(!state.set_active_zoom(crate::zoom::ZoomAction::In));
    assert_eq!(
        state.pointer_cursor(&key, 100.0, 100.0),
        tinshell_ui::CursorRole::Default
    );
    state.apply_mpris_command(MprisCommand::Play);
    assert!(state.window_state(id).unwrap().loading);
    assert!(state.window_state(id).unwrap().path.is_empty());
    assert!(!state.window_state(id).unwrap().controls.visible);

    settle_media_loads(&mut state);
    let state_now = state.window_state(id).unwrap();
    assert!(!state_now.loading);
    assert_eq!(state_now.path, a);
    assert_eq!(state_now.mode, MediaWindowMode::Transport);
    assert_eq!(state.active_status().unwrap().title, "a");
    let before = state.active_status().unwrap().pause;
    assert!(state.handle_key(Key::Character(' '), Modifiers::default()));
    assert_ne!(state.active_status().unwrap().pause, before);

    state.window_event(&key, &window_drop(vec![b.clone()]));
    assert!(state.window_state(id).unwrap().loading);
    settle_media_loads(&mut state);
    assert_eq!(state.window_state(id).unwrap().path, b);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deferred_load_failure_clears_placeholder_and_keeps_previous_content() {
    let dir = scratch("app", "deferred-fail");
    let image = photo(&dir);
    let broken = dir.join("broken.png");
    std::fs::write(&broken, b"not an image").unwrap();
    let broken = broken.to_string_lossy().into_owned();
    let mut state = app(&dir);
    state.new_surface_deferred(Some(&broken)).unwrap();
    let id = state.active_window_id().unwrap();
    assert!(state.window_state(id).unwrap().loading);
    settle_media_loads(&mut state);
    assert!(!state.window_state(id).unwrap().loading);
    assert!(state.window_state(id).unwrap().empty);
    let layout = state.layout_for(id).unwrap();
    assert_eq!(
        layout.footer,
        Some(tinshell_ui::chrome::status_bar_rect(670.0, 380.0))
    );

    state.open_path(Some(&image)).unwrap();
    assert_eq!(state.window_state(id).unwrap().path, image);
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Viewer
    );
    state.open_path_deferred(Some(&broken)).unwrap();
    assert!(state.window_state(id).unwrap().loading);
    settle_media_loads(&mut state);
    assert!(!state.window_state(id).unwrap().loading);
    assert_eq!(state.window_state(id).unwrap().path, image);
    assert_eq!(
        state.window_state(id).unwrap().mode,
        MediaWindowMode::Viewer
    );
    assert!(state.handle_key(Key::Character('+'), Modifiers::default()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deferred_animated_gif_load_becomes_ready_with_animation() {
    let dir = scratch("app", "deferred-gif");
    let gif = dir.join("loop.gif");
    std::fs::write(&gif, crate::animated::tests::two_frame_gif()).unwrap();
    let gif_s = gif.to_string_lossy().into_owned();
    let mut state = app(&dir);
    state.new_surface_deferred(Some(&gif_s)).unwrap();
    settle_media_loads(&mut state);
    let id = state.active_window_id().unwrap();
    let state_now = state.window_state(id).unwrap();
    assert!(!state_now.loading);
    assert!(!state_now.empty);
    assert_eq!(state_now.mode, MediaWindowMode::Viewer);
    assert!(state_now.animation.is_some());
    assert!(state_now.img_w > 0 && state_now.img_h > 0);
    assert_eq!(
        state.layout_for(id).unwrap().footer.unwrap().height,
        tinshell_ui::chrome::STATUS_HEIGHT
    );
    assert!(state_now.animation_frames() > 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deferred_audio_load_shows_folder_cover_art() {
    let dir = scratch("app", "deferred-cover");
    let cover = dir.join("cover.png");
    std::fs::write(&cover, png_bytes()).unwrap();
    let track = dir.join("track.mp3");
    std::fs::write(&track, b"no embedded tags").unwrap();
    let track_s = track.to_string_lossy().into_owned();
    let mut state = app(&dir);
    state.new_surface_deferred(Some(&track_s)).unwrap();
    settle_media_loads(&mut state);
    let id = state.active_window_id().unwrap();
    let window_state = state.window_state(id).unwrap();
    assert_eq!(window_state.mode, MediaWindowMode::Transport);
    let art = window_state.art_frame.as_ref().expect("folder cover art");
    assert_eq!((art.width, art.height), (4, 2));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn empty_window_defers_backend_factory_and_mpris_gate() {
    use std::rc::Rc as TestRc;
    let dir = scratch("app", "lazy-backend");
    let calls = TestRc::new(std::cell::Cell::new(0usize));
    let counter = TestRc::clone(&calls);
    let mut state = MediaApp::mount_with_factory(
        env(&dir),
        &[],
        Box::new(move || {
            counter.set(counter.get() + 1);
            Box::new(SimulatedBackend::new(Some(60_000_000_000)))
        }),
    )
    .unwrap();
    state.set_hyprland(Box::new(NoopHyprland));
    state.new_surface(None).unwrap();
    assert!(
        state
            .window_state(state.active_window_id().unwrap())
            .unwrap()
            .empty
    );
    assert_eq!(
        calls.get(),
        0,
        "empty media window must not create a backend"
    );
    assert!(
        state.mpris.is_none(),
        "empty media window must not claim MPRIS"
    );
    assert!(!state.mpris_gate);
    let track = audio(&dir, "a.mp3");
    state.open_path(Some(&track)).unwrap();
    assert_eq!(
        calls.get(),
        1,
        "loading media creates the backend on demand"
    );
    assert!(state.mpris_gate);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dragging_out_transport_offers_the_current_playlist_entry() {
    let dir = scratch("app", "drag-transport");
    let a = audio(&dir, "a.mp3");
    let b = audio(&dir, "b.mp3");
    let mut state = app(&dir);
    state.open_path(Some(&a)).unwrap();
    state.append_to_active(&b).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), 10.0, 10.0, 7),
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 26.0, 26.0, 7),
    );
    let request = state.take_drag_start().expect("transport starts drag");
    assert_eq!(request.serial, 7);
    assert_eq!(request.paths, vec![b]);
    let _ = std::fs::remove_dir_all(dir);
}

fn window_touch(phase: TouchPhase, id: i32, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Touch {
        window: tinshell_app::WindowId(1),
        phase,
        id,
        x,
        y,
    }
}

fn zoomed_photo_app(dir: &Path) -> (MediaApp, usize) {
    let image = photo(dir);
    let mut state = app(dir);
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    let window = state.window_state_mut(id).unwrap();
    window.configure(670.0, 380.0, 1.0);
    window.img_w = 320;
    window.img_h = 200;
    state.set_active_zoom(crate::zoom::ZoomAction::In);
    (state, id)
}

#[test]
fn pointer_drag_pans_zoomed_viewer_and_clamps_at_edges() {
    let dir = scratch("app", "pointer-pan");
    let (mut state, id) = zoomed_photo_app(&dir);
    let key = format!("media-{id}");
    assert!(state.window_state(id).unwrap().can_pan());
    assert_eq!(
        state.pointer_cursor(&key, 300.0, 150.0),
        tinshell_ui::CursorRole::Grab
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), 300.0, 150.0, 11),
    );
    assert_eq!(
        state.pointer_cursor(&key, 300.0, 150.0),
        tinshell_ui::CursorRole::Grabbing
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 320.0, 160.0, 11),
    );
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset { x: 20.0, y: 10.0 }
    );
    assert!(state.take_drag_start().is_none());
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 2000.0, 2000.0, 11),
    );
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset { x: 45.0, y: 47.5 }
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Release(0x110), 2000.0, 2000.0, 11),
    );
    assert_eq!(
        state.pointer_cursor(&key, 300.0, 150.0),
        tinshell_ui::CursorRole::Grab
    );
    assert!(state.take_drag_start().is_none());

    state.set_active_zoom(crate::zoom::ZoomAction::Fit);
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset::default()
    );
    assert_eq!(
        state.pointer_cursor(&key, 300.0, 150.0),
        tinshell_ui::CursorRole::Default
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), 10.0, 10.0, 12),
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 26.0, 26.0, 12),
    );
    assert!(state.take_drag_start().is_some());
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Release(0x110), 26.0, 26.0, 12),
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn wheel_and_touchpad_axis_zoom_anchor_at_pointer_and_reset_accumulator() {
    let dir = scratch("app", "scroll-axis");
    let image = photo(&dir);
    let mut state = app(&dir);
    state.open_path(Some(&image)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    let window = state.window_state_mut(id).unwrap();
    window.configure(670.0, 380.0, 1.0);
    window.img_w = 320;
    window.img_h = 200;
    let anchor = (200.0, 100.0);
    let before = state
        .window_state(id)
        .unwrap()
        .current_picture_rect()
        .unwrap();
    let u = (anchor.0 - before.x) / before.width;
    let v = (anchor.1 - before.y) / before.height;
    state.window_event(
        &key,
        &window_pointer_delta_axis(&key, 0.0, -15.0, anchor.0, anchor.1),
    );
    let after = state
        .window_state(id)
        .unwrap()
        .current_picture_rect()
        .unwrap();
    assert!((after.x + u * after.width - anchor.0).abs() < 1e-9);
    assert!((after.y + v * after.height - anchor.1).abs() < 1e-9);
    assert!(matches!(
        state.window_state(id).unwrap().zoom,
        crate::zoom::Zoom::Scaled(scale) if (scale - 2.375).abs() < 1e-9
    ));
    assert!(state.take_drag_start().is_none());

    state.set_active_zoom(crate::zoom::ZoomAction::Fit);
    let scroll = |dy: f64, stop: bool| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind: PointerKind::ScrollAxis {
            dx: 0.0,
            dy,
            source: tinshell_app::AxisSource::Finger,
            stop,
            timestamp_ms: 0,
        },
        source: tinshell_app::InputSource::Pointer,
        x: 300.0,
        y: 150.0,
        modifiers: Default::default(),
        serial: None,
    };
    for _ in 0..5 {
        state.window_event(&key, &scroll(-2.5, false));
    }
    assert_eq!(state.window_state(id).unwrap().zoom, crate::zoom::Zoom::Fit);
    state.window_event(&key, &scroll(0.0, true));
    for _ in 0..5 {
        state.window_event(&key, &scroll(-2.5, false));
    }
    assert_eq!(state.window_state(id).unwrap().zoom, crate::zoom::Zoom::Fit);
    state.window_event(&key, &scroll(-2.5, false));
    assert!(matches!(
        state.window_state(id).unwrap().zoom,
        crate::zoom::Zoom::Scaled(scale) if (scale - 2.375).abs() < 1e-9
    ));
    let _ = std::fs::remove_dir_all(dir);
}

fn window_pointer_delta_axis(_key: &str, dx: f64, dy: f64, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind: PointerKind::Axis { dx, dy },
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

#[test]
fn touch_pinch_scales_and_pans_and_cancels_pending_button_tap() {
    let dir = scratch("app", "touch-pinch");
    let (mut state, id) = zoomed_photo_app(&dir);
    state.set_active_zoom(crate::zoom::ZoomAction::Fit);
    let key = format!("media-{id}");
    state.window_event(&key, &window_touch(TouchPhase::Down, 1, 300.0, 190.0));
    state.window_event(&key, &window_touch(TouchPhase::Down, 2, 400.0, 190.0));
    assert!(state.take_drag_start().is_none());
    state.window_event(&key, &window_touch(TouchPhase::Motion, 1, 250.0, 190.0));
    state.window_event(&key, &window_touch(TouchPhase::Motion, 2, 450.0, 190.0));
    let zoomed = state.window_state(id).unwrap();
    assert!(matches!(zoomed.zoom, crate::zoom::Zoom::Scaled(scale) if (scale - 3.8).abs() < 1e-9));
    assert!(zoomed.can_pan());
    let pan_before = zoomed.pan;
    assert!(state.take_drag_start().is_none());
    state.window_event(&key, &window_touch(TouchPhase::Motion, 1, 290.0, 190.0));
    state.window_event(&key, &window_touch(TouchPhase::Motion, 2, 490.0, 190.0));
    let zoomed = state.window_state(id).unwrap();
    assert!(matches!(zoomed.zoom, crate::zoom::Zoom::Scaled(scale) if (scale - 3.8).abs() < 1e-9));
    let pan_snapshot = zoomed.pan;
    assert!((pan_snapshot.x - pan_before.x - 40.0).abs() < 1e-9);
    assert!(state.take_drag_start().is_none());
    state.window_event(&key, &window_touch(TouchPhase::Up, 1, 290.0, 190.0));
    state.window_event(&key, &window_touch(TouchPhase::Motion, 2, 600.0, 300.0));
    assert_eq!(state.window_state(id).unwrap().pan, pan_snapshot);
    state.window_event(&key, &window_touch(TouchPhase::Up, 2, 600.0, 300.0));

    state.set_active_zoom(crate::zoom::ZoomAction::Fit);
    let zoom = state.layout_for(id).unwrap().zoom.unwrap();
    let (zx, zy) = center(zoom);
    state.window_event(&key, &window_touch(TouchPhase::Down, 3, zx, zy));
    state.window_event(&key, &window_touch(TouchPhase::Down, 4, zx + 20.0, zy));
    state.window_event(&key, &window_touch(TouchPhase::Up, 3, zx, zy));
    state.window_event(&key, &window_touch(TouchPhase::Up, 4, zx + 20.0, zy));
    assert_eq!(state.window_state(id).unwrap().zoom, crate::zoom::Zoom::Fit);
    state.window_event(&key, &window_touch(TouchPhase::Down, 5, zx, zy));
    state.window_event(&key, &window_touch(TouchPhase::Up, 5, zx, zy));
    assert_eq!(
        state.window_state(id).unwrap().zoom,
        crate::zoom::Zoom::Scaled(1.0)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn single_touch_drag_pans_zoomed_viewer_within_bounds() {
    let dir = scratch("app", "touch-pan");
    let (mut state, id) = zoomed_photo_app(&dir);
    let key = format!("media-{id}");
    state.window_event(&key, &window_touch(TouchPhase::Down, 1, 300.0, 150.0));
    state.window_event(&key, &window_touch(TouchPhase::Motion, 1, 350.0, 220.0));
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset { x: 45.0, y: 47.5 }
    );
    state.window_event(&key, &window_touch(TouchPhase::Motion, 1, 0.0, 0.0));
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset { x: -45.0, y: -47.5 }
    );
    assert!(state.take_drag_start().is_none());
    state.window_event(&key, &window_touch(TouchPhase::Cancel, 1, 0.0, 0.0));
    assert!(state.take_drag_start().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn configure_resize_reclamps_pan_and_fingerprint_tracks_pan_and_scale() {
    let dir = scratch("app", "pan-resize");
    let (mut state, id) = zoomed_photo_app(&dir);
    let key = format!("media-{id}");
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), 300.0, 150.0, 21),
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 310.0, 155.0, 21),
    );
    let before = state.render_fingerprint();
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 330.0, 165.0, 21),
    );
    assert_ne!(state.render_fingerprint(), before);
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Release(0x110), 330.0, 165.0, 21),
    );
    let pan = state.window_state(id).unwrap().pan;
    assert!(pan.x > 0.0 && pan.y > 0.0);
    state.window_event(
        &key,
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 800,
            height: 500,
        },
    );
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset::default()
    );
    assert!(!state.window_state(id).unwrap().can_pan());

    state
        .window_state_mut(id)
        .unwrap()
        .set_zoom(crate::zoom::ZoomAction::Actual);
    let surface = state.render_window(&key, 670, 380, 2.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (1340, 760));
    assert_eq!(state.window_state(id).unwrap().device_scale, 2.0);
    let picture = state
        .window_state(id)
        .unwrap()
        .current_picture_rect()
        .unwrap();
    assert_eq!((picture.width, picture.height), (160.0, 100.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn video_frame_pans_like_viewer_content_and_keeps_drag_out_at_fit() {
    let dir = scratch("app", "video-pan");
    let track = audio(&dir, "clip.mp4");
    let mut state = app(&dir);
    state.open_path(Some(&track)).unwrap();
    let id = state.active_window_id().unwrap();
    let key = format!("media-{id}");
    let window = state.window_state_mut(id).unwrap();
    window.configure(670.0, 380.0, 1.0);
    window.apply_video_frame(Some(crate::pipeline::Frame::solid(
        320,
        200,
        [255, 0, 0, 255],
    )));
    assert!(state.set_active_zoom(crate::zoom::ZoomAction::In));
    assert!(state.window_state(id).unwrap().can_pan());
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Press(0x110), 300.0, 150.0, 31),
    );
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Motion, 320.0, 170.0, 31),
    );
    assert_eq!(
        state.window_state(id).unwrap().pan,
        crate::zoom::PanOffset { x: 20.0, y: 20.0 }
    );
    assert!(state.take_drag_start().is_none());
    state.window_event(
        &key,
        &window_pointer_serial(PointerKind::Release(0x110), 320.0, 170.0, 31),
    );
    let _ = std::fs::remove_dir_all(dir);
}
