use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use tinshell_app::{
    AppEnv, AppIdentity, HostError, InputSource, KeyModifiers, PointerKind, WindowApplication,
    WindowBridge, WindowEvent, WindowId, WindowPresenter,
};
use tinshell_clipboard::app::ClipboardApp;
use tinshell_launcher::app::LauncherApp;
use tinshell_notifications::app::NotificationsApp;
use tinshell_notifications::notifd::NotificationInput;
use tinshell_notifications::persistence::MemoryPersistence;
use tinshell_paths::{MapEnv, Paths};
use tinshell_polkit::app::PolkitApp;
use tinshell_polkit::service::AgentBackends;
use tinshell_portal::app::PortalApp;
use tinshell_portal::chooser::ChooserMode;
use tinshell_portal::dbus::DbusValue;
use tinshell_promptd::app::PromptdApp;
use tinshell_promptd::dialog::{InputMode, PromptRequest};
use tinshell_window::{InputRegion, KeyboardInteractivity, WindowKind, WindowSpec};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Fixture {
    dir: PathBuf,
    env: AppEnv,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-window-apps-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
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
                ),
        )
        .unwrap();
        Self {
            dir,
            env: AppEnv {
                identity: AppIdentity::development(name, name),
                paths,
            },
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Default)]
struct FakePresenter {
    next: u32,
    created: Vec<WindowSpec>,
    presented: Vec<(WindowId, i32, i32)>,
    destroyed: Vec<WindowId>,
}

impl WindowPresenter for FakePresenter {
    fn create_window(&mut self, spec: WindowSpec, _scale: i32) -> Result<WindowId, HostError> {
        self.created.push(spec);
        self.next += 1;
        Ok(WindowId(self.next))
    }

    fn present(
        &mut self,
        window: WindowId,
        surface: &cairo::ImageSurface,
    ) -> Result<(), HostError> {
        self.presented
            .push((window, surface.width(), surface.height()));
        Ok(())
    }

    fn set_input_region(
        &mut self,
        _window: WindowId,
        _region: &InputRegion,
    ) -> Result<(), HostError> {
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
        Ok(())
    }
}

fn configure(
    presenter: &mut FakePresenter,
    bridge: &mut WindowBridge,
    app: &mut impl WindowApplication,
    key: &str,
    width: u32,
    height: u32,
) {
    let id = bridge.window_id(key).expect("window is bound");
    assert!(
        bridge
            .handle_event(
                presenter,
                app,
                &WindowEvent::Configure {
                    window: id,
                    width,
                    height,
                },
            )
            .unwrap()
    );
}

fn pointer_event(window: WindowId, kind: PointerKind, x: f64, y: f64) -> WindowEvent {
    WindowEvent::Pointer {
        window,
        kind,
        source: InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    }
}

fn surface_bytes(surface: &cairo::ImageSurface) -> Vec<u8> {
    surface.flush();
    let stride = surface.stride() as usize;
    let height = surface.height() as usize;
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(&data[..stride * height]))
        .unwrap();
    bytes
}

fn key_event(window: WindowId, keysym: u32, utf8: &str) -> WindowEvent {
    WindowEvent::Key {
        window,
        keycode: 0,
        keysym: Some(keysym),
        utf8: Some(utf8.to_string()),
        pressed: true,
        modifiers: KeyModifiers::default(),
    }
}

#[test]
fn clipboard_window_attaches_renders_and_routes_input() {
    let fixture = Fixture::new("clipboard");
    let mut app = ClipboardApp::mount(fixture.env.clone(), &[]).unwrap();
    let store = app.store.clone();
    app.picker.show(&store);
    app.set_monitor_size(1000.0, 768.0);

    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    assert_eq!(presenter.created.len(), 1);
    match &presenter.created[0].kind {
        WindowKind::Layer(spec) => {
            assert!(spec.namespace.contains("clipboard-picker"));
            assert_eq!(spec.keyboard, KeyboardInteractivity::Exclusive);
        }
        other => panic!("expected layer window, got {other:?}"),
    }
    configure(&mut presenter, &mut bridge, &mut app, "picker", 420, 300);
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.presented.len(), 1);
    assert!(presenter.presented[0].2 > 0);

    let id = bridge.window_id("picker").unwrap();
    bridge
        .handle_event(&mut presenter, &mut app, &key_event(id, 97, "a"))
        .unwrap();
    assert_eq!(app.picker.query(), "a");
    bridge
        .handle_event(&mut presenter, &mut app, &WindowEvent::Close(id))
        .unwrap();
    assert!(!app.picker.visible);
    assert_eq!(presenter.destroyed, vec![id]);
}

#[test]
fn launcher_window_attaches_renders_and_routes_keys() {
    let fixture = Fixture::new("launcher");
    let mut app = LauncherApp::mount(fixture.env.clone(), &[]).unwrap();
    app.window.visible = true;

    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    assert_eq!(presenter.created.len(), 1);
    match &presenter.created[0].kind {
        WindowKind::Layer(spec) => {
            assert!(spec.namespace.contains("launcher"));
            assert_eq!(spec.keyboard, KeyboardInteractivity::Exclusive);
        }
        other => panic!("expected layer window, got {other:?}"),
    }
    configure(&mut presenter, &mut bridge, &mut app, "launcher", 620, 420);
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.presented[0].1, 620);
    assert_eq!(presenter.presented[0].2, 420);

    let id = bridge.window_id("launcher").unwrap();
    bridge
        .handle_event(&mut presenter, &mut app, &key_event(id, 97, "a"))
        .unwrap();
    assert_eq!(app.window.input.text(), "a");
    assert!(!app.window.results.is_empty() || app.window.input.text() == "a");
    bridge
        .handle_event(&mut presenter, &mut app, &WindowEvent::Close(id))
        .unwrap();
    assert!(!app.window.visible);
}

#[test]
fn notifications_windows_attach_render_and_route_centre_input() {
    let fixture = Fixture::new("notifications");
    let now = tinshell_notifications::app::now_ms();
    let mut app = NotificationsApp::mount_with(
        fixture.env.clone(),
        &[],
        Box::new(MemoryPersistence::default()),
        now,
    )
    .unwrap();
    app.accept_notification(NotificationInput::new("chat", "one", "body"), now);
    assert!(app.popups.visible);

    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id("popups").is_some());
    configure(&mut presenter, &mut bridge, &mut app, "popups", 800, 600);
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);

    app.show_centre();
    bridge.sync(&mut presenter, &app).unwrap();
    let centre_id = bridge.window_id("centre").expect("centre bound");
    configure(&mut presenter, &mut bridge, &mut app, "centre", 500, 220);
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert!(
        presenter
            .presented
            .iter()
            .any(|(id, _, _)| *id == centre_id)
    );

    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &key_event(centre_id, 0xff1b, "\u{1b}"),
        )
        .unwrap();
    assert!(!app.centre_visible);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id("centre").is_none());
    assert!(presenter.destroyed.contains(&centre_id));
}

#[test]
fn promptd_window_attaches_renders_and_routes_keys() {
    let fixture = Fixture::new("promptd");
    let mut app = PromptdApp::mount(fixture.env.clone(), &[]).unwrap();
    assert_eq!(
        app.backend
            .ask(PromptRequest {
                mode: InputMode::Masked,
                title: "Password".into(),
                body: Some("Enter".into()),
                placeholder: None,
            })
            .unwrap(),
        tinshell_promptd::backend::BackendStep::Pending
    );

    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id("dialog").is_some());
    match &presenter.created[0].kind {
        WindowKind::Layer(spec) => {
            assert!(spec.namespace.contains("promptd"));
            assert_eq!(spec.keyboard, KeyboardInteractivity::Exclusive);
        }
        other => panic!("expected layer window, got {other:?}"),
    }
    configure(&mut presenter, &mut bridge, &mut app, "dialog", 420, 160);
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert!(presenter.presented[0].1 > 0);

    let id = bridge.window_id("dialog").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &key_event(id, u32::from('x'), "x"),
        )
        .unwrap();
    assert_eq!(
        app.dialog_state()
            .map(|state| state.entry.text().to_string()),
        Some("x".to_string())
    );
    bridge
        .handle_event(&mut presenter, &mut app, &WindowEvent::Close(id))
        .unwrap();
    assert!(!app.dialog_state().is_some_and(|state| state.visible));
}

#[test]
fn portal_window_attaches_renders_and_routes_keys() {
    let fixture = Fixture::new("portal");
    let mut app = PortalApp::mount_with_bus_address(
        fixture.env.clone(),
        &[],
        Some(format!(
            "unix:path={}",
            fixture.dir.join("missing-bus.sock").display()
        )),
    )
    .unwrap();
    app.backend
        .start_request(
            ChooserMode::OpenFile,
            "/org/freedesktop/portal/desktop/request/test/1".to_string(),
            "test.app".to_string(),
            tinshell_portal::request::RequestWindow {
                parent_window: String::new(),
                title: "Open File".to_string(),
            },
            &BTreeMap::<String, DbusValue>::new(),
            tinshell_portal::request::ReplyTarget {
                destination: ":1.99".to_string(),
                reply_serial: 7,
            },
        )
        .unwrap();
    let handle = app.backend.active_handles()[0].clone();

    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id(&handle).is_some());
    match &presenter.created[0].kind {
        WindowKind::Xdg { app_id, title, .. } => {
            assert!(app_id.contains("io.Astal.portal"));
            assert_eq!(title, "Open File");
        }
        other => panic!("expected xdg window, got {other:?}"),
    }
    configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
    assert_eq!(presenter.presented[0].1, 630);

    let id = bridge.window_id(&handle).unwrap();
    bridge
        .handle_event(&mut presenter, &mut app, &key_event(id, 0xff1b, "\u{1b}"))
        .unwrap();
    let replies = app.backend.take_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].code, 1);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id(&handle).is_none());
}

#[test]
fn portal_window_routes_pointer_hover_selection_and_accept() {
    let fixture = Fixture::new("portal-pointer");
    std::fs::write(fixture.dir.join("home").join("alpha.txt"), b"hello").unwrap();
    let mut app = PortalApp::mount_with_bus_address(
        fixture.env.clone(),
        &[],
        Some(format!(
            "unix:path={}",
            fixture.dir.join("missing-bus.sock").display()
        )),
    )
    .unwrap();
    app.backend
        .start_request(
            ChooserMode::OpenFile,
            "/org/freedesktop/portal/desktop/request/test/1".to_string(),
            "test.app".to_string(),
            tinshell_portal::request::RequestWindow {
                parent_window: String::new(),
                title: "Open File".to_string(),
            },
            &BTreeMap::<String, DbusValue>::new(),
            tinshell_portal::request::ReplyTarget {
                destination: ":1.99".to_string(),
                reply_serial: 7,
            },
        )
        .unwrap();
    let handle = app.backend.active_handles()[0].clone();

    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
    let id = bridge.window_id(&handle).unwrap();
    let base = surface_bytes(&app.render_window(&handle, 630, 420, 1.0).unwrap());

    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Motion, 200.0, 95.0),
        )
        .unwrap();
    let hovered = surface_bytes(&app.render_window(&handle, 630, 420, 1.0).unwrap());
    assert_ne!(base, hovered);

    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Press(0x110), 200.0, 95.0),
        )
        .unwrap();
    assert_eq!(
        app.render_window(&handle, 630, 420, 1.0)
            .map(|surface| surface.width()),
        Ok(630)
    );
    assert!(app.backend.window(&handle).is_some_and(|window| {
        window
            .picked_entries()
            .iter()
            .any(|entry| entry.name == "alpha.txt")
    }));
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Release(0x110), 200.0, 95.0),
        )
        .unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Press(0x110), 200.0, 95.0),
        )
        .unwrap();
    let replies = app.backend.take_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].code, 0);
    assert!(
        replies[0]
            .uris
            .as_ref()
            .is_some_and(|uris| uris.iter().any(|uri| uri.ends_with("/alpha.txt")))
    );
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id(&handle).is_none());
}

#[test]
fn portal_pointer_clicks_header_toggle_and_cancel_button() {
    let fixture = Fixture::new("portal-pointer-buttons");
    let mut app = PortalApp::mount_with_bus_address(
        fixture.env.clone(),
        &[],
        Some(format!(
            "unix:path={}",
            fixture.dir.join("missing-bus.sock").display()
        )),
    )
    .unwrap();
    app.backend
        .start_request(
            ChooserMode::OpenFile,
            "/org/freedesktop/portal/desktop/request/test/2".to_string(),
            "test.app".to_string(),
            tinshell_portal::request::RequestWindow {
                parent_window: String::new(),
                title: "Open File".to_string(),
            },
            &BTreeMap::<String, DbusValue>::new(),
            tinshell_portal::request::ReplyTarget {
                destination: ":1.99".to_string(),
                reply_serial: 8,
            },
        )
        .unwrap();
    let handle = app.backend.active_handles()[0].clone();
    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
    let id = bridge.window_id(&handle).unwrap();

    // Hidden-files button is the first trailing header control, left of the
    // preview toggle in the shared header slots.
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Press(0x110), 540.0, 23.0),
        )
        .unwrap();
    assert!(
        app.backend
            .window(&handle)
            .is_some_and(|window| window.hidden)
    );
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Press(0x110), 540.0, 23.0),
        )
        .unwrap();
    assert!(
        !app.backend
            .window(&handle)
            .is_some_and(|window| window.hidden)
    );

    // Cancel glyph sits left of Accept in the thin footer strip.
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &pointer_event(id, PointerKind::Press(0x110), 582.0, 407.0),
        )
        .unwrap();
    let replies = app.backend.take_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].code, 1);
}

#[test]
fn polkit_owns_no_window_and_renders_no_dialog() {
    let fixture = Fixture::new("polkit");
    let mut app = PolkitApp::mount_with_backends(
        fixture.env.clone(),
        &[],
        AgentBackends::production(&fixture.env),
    )
    .unwrap();
    let mut presenter = FakePresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(presenter.created.is_empty());
    assert!(app.render_window("dialog", 10, 10, 1.0).is_err());
}
