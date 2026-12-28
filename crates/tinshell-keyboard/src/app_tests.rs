use super::*;
use crate::layout::KeyAlign;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tinshell_paths::{MapEnv, Paths};
use tinshell_ui::{InputEvent, PointerButton};

#[derive(Default)]
struct ProbeState {
    monitors: Vec<MonitorInfo>,
    active: Option<ActiveWindowInfo>,
    monitor_calls: usize,
    active_calls: usize,
}

struct StubProbe(Rc<RefCell<ProbeState>>);

impl WindowProbe for StubProbe {
    fn monitors(&mut self) -> Vec<MonitorInfo> {
        let mut state = self.0.borrow_mut();
        state.monitor_calls += 1;
        state.monitors.clone()
    }

    fn active_window(&mut self) -> Option<ActiveWindowInfo> {
        let mut state = self.0.borrow_mut();
        state.active_calls += 1;
        state.active.clone()
    }
}

struct RecordingBackend {
    log: Rc<RefCell<Vec<String>>>,
    daemon: Rc<RefCell<bool>>,
}

impl KeyBackend for RecordingBackend {
    fn ensure_daemon(&mut self) {
        *self.daemon.borrow_mut() = true;
    }

    fn send_key(&mut self, keysym: &str) {
        self.log.borrow_mut().push(format!("key:{keysym}"));
    }

    fn send_text(&mut self, text: &str) {
        self.log.borrow_mut().push(format!("text:{text}"));
    }

    fn send_key_checked(&mut self, keysym: &str) -> bool {
        self.log.borrow_mut().push(format!("checked:{keysym}"));
        true
    }
}

fn test_env(name: &str) -> (PathBuf, AppEnv) {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-keyboard-app-{}--{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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
    (
        dir.clone(),
        AppEnv {
            identity: tinshell_app::AppIdentity::development("keyboard", "keyboard"),
            paths,
        },
    )
}

struct Harness {
    dir: PathBuf,
    app: KeyboardApp,
    log: Rc<RefCell<Vec<String>>>,
    daemon: Rc<RefCell<bool>>,
    probe: Rc<RefCell<ProbeState>>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn harness(name: &str, config_override: Option<&str>, monitors: Vec<MonitorInfo>) -> Harness {
    let (dir, env) = test_env(name);
    if let Some(contents) = config_override {
        fs::create_dir_all(&env.paths.config_dir).unwrap();
        fs::write(env.paths.config_file("keyboard"), contents).unwrap();
    }
    let log = Rc::new(RefCell::new(Vec::new()));
    let daemon = Rc::new(RefCell::new(false));
    let probe = Rc::new(RefCell::new(ProbeState {
        monitors,
        active: None,
        monitor_calls: 0,
        active_calls: 0,
    }));
    let backend = RecordingBackend {
        log: Rc::clone(&log),
        daemon: Rc::clone(&daemon),
    };
    let app = KeyboardApp::mount_with(
        env,
        &[],
        Box::new(backend),
        Box::new(StubProbe(Rc::clone(&probe))),
    )
    .unwrap();
    Harness {
        dir,
        app,
        log,
        daemon,
        probe,
    }
}

#[test]
fn modifier_keysyms_do_not_map_to_keyboard_input() {
    for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
        assert_eq!(key_from_window_event(Some(keysym), None), None);
    }
    assert_eq!(key_from_window_event(Some(0xff51), None), Some(Key::Left));
    assert_eq!(
        key_from_window_event(Some(u32::from('a')), Some("a")),
        Some(Key::Character('a'))
    );
}

fn key_def(
    keysym: Option<&str>,
    action: Option<KeyAction>,
    text: Option<&str>,
    repeat: bool,
) -> KeyDef {
    KeyDef {
        label: None,
        keysym: keysym.map(str::to_string),
        shift_keysym: None,
        text: text.map(str::to_string),
        swipe_keysym: None,
        action,
        width: None,
        repeat,
        align: KeyAlign::Center,
    }
}

fn drain_log(log: &Rc<RefCell<Vec<String>>>) -> Vec<String> {
    log.borrow_mut().drain(..).collect()
}

#[test]
fn enabled_mount_migrates_layout_and_show_mode_and_start_runs_daemon_and_probe() {
    let mut h = harness(
        "migrate",
        Some(r#"{"enabled":true,"layout":"thumbs","showMode":"auto"}"#),
        vec![MonitorInfo {
            width: 2880.0,
            height: 1800.0,
            transform: 0,
            scale: 2.0,
        }],
    );
    assert!(h.app.enabled);
    assert_eq!(h.app.layout, Layout::Thumbs);
    assert_eq!(h.app.state.layout(), Layout::Thumbs);
    assert_eq!(h.app.state.show_mode(), ShowMode::Auto);
    assert_eq!(h.app.show_mode(), "auto");
    assert!(h.app.config.get("layout").is_none());
    assert!(h.app.config.get("showMode").is_none());
    assert!(!*h.daemon.borrow());
    h.app.start();
    assert!(*h.daemon.borrow());
    assert_eq!(h.probe.borrow().monitor_calls, 1);
    assert_eq!(h.app.monitor_width, 1440.0);
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(h.app.env.paths.config_file("keyboard")).unwrap())
            .unwrap();
    assert!(saved.get("layout").is_none());
    assert!(saved.get("showMode").is_none());
    h.app.config.reload().unwrap();
    assert!(h.app.config.get("showMode").is_none());
    let stored: Value = serde_json::from_str(
        &fs::read_to_string(h.app.env.paths.state_file("keyboard", "state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["layout"], Value::from("thumbs"));
    assert_eq!(stored["showMode"], Value::from("auto"));
}

#[test]
fn disabled_mount_leaves_config_and_state_untouched() {
    let mut h = harness(
        "disabledmount",
        Some(r#"{"enabled":false,"layout":"thumbs"}"#),
        vec![],
    );
    assert!(!h.app.enabled);
    assert_eq!(h.app.layout, Layout::Standard);
    assert!(h.app.config.get("layout").is_some());
    assert!(
        !h.app
            .env
            .paths
            .state_file("keyboard", "state.json")
            .exists()
    );
    h.app.start();
    assert!(!*h.daemon.borrow());
    assert_eq!(h.probe.borrow().monitor_calls, 0);
}

#[test]
fn ensure_started_runs_the_startup_probe_and_daemon_once() {
    let mut h = harness(
        "ensure-started",
        Some(r#"{"enabled":true}"#),
        vec![MonitorInfo {
            width: 2880.0,
            height: 1800.0,
            transform: 0,
            scale: 2.0,
        }],
    );
    h.app.ensure_started();
    assert!(*h.daemon.borrow());
    assert_eq!(h.probe.borrow().monitor_calls, 1);
    assert_eq!(h.app.monitor_width, 1440.0);
    h.app.ensure_started();
    assert_eq!(h.probe.borrow().monitor_calls, 1);
}

#[test]
fn show_hide_toggle_and_timer_lifecycle() {
    let mut h = harness(
        "visibility",
        Some(r#"{"enabled":true}"#),
        vec![MonitorInfo {
            width: 2880.0,
            height: 1800.0,
            transform: 0,
            scale: 2.0,
        }],
    );
    h.app.start();
    assert!(!h.app.visible);
    h.app.show_keyboard();
    assert!(h.app.visible);
    assert_eq!(h.app.next_deadline(), Some(1_000));
    h.app.hide_keyboard();
    assert!(!h.app.visible);
    assert_eq!(h.app.next_deadline(), None);
    h.app.toggle();
    assert!(h.app.visible);
    h.app.toggle();
    assert!(!h.app.visible);
    h.app.toggle();
    h.app.tick(1_000);
    assert!(h.app.visible);
    assert_eq!(h.app.next_deadline(), Some(2_000));
}

#[test]
fn fullscreen_poll_hides_and_monitor_poll_refits_layout() {
    let mut h = harness(
        "polls",
        Some(r#"{"enabled":true}"#),
        vec![MonitorInfo {
            width: 2880.0,
            height: 1800.0,
            transform: 0,
            scale: 2.0,
        }],
    );
    h.app.start();
    h.app.show_keyboard();
    h.probe.borrow_mut().monitors = vec![MonitorInfo {
        width: 5760.0,
        height: 1800.0,
        transform: 0,
        scale: 2.0,
    }];
    h.app.tick(1_000);
    assert!(h.app.visible);
    h.app.tick(2_000);
    assert_eq!(h.app.monitor_width, 2880.0);
    let frame = h.app.frame(2880.0).unwrap();
    assert_eq!(frame.unit_px, 67.0);
    h.probe.borrow_mut().active = Some(ActiveWindowInfo {
        fullscreen: true,
        class: "kitty".to_string(),
    });
    h.app.tick(3_000);
    assert!(!h.app.visible);
    assert_eq!(h.app.next_deadline(), None);
}

#[test]
fn tablet_edges_follow_show_mode_and_hide_unconditionally_on_off() {
    let mut h = harness(
        "tabletedge",
        Some(r#"{"enabled":true,"showMode":"hide"}"#),
        vec![MonitorInfo {
            width: 1440.0,
            height: 900.0,
            transform: 0,
            scale: 1.0,
        }],
    );
    h.app.start();
    h.app.apply_tablet_state(true, true, true, false);
    h.app.tick(500);
    assert!(!h.app.visible);
    h.app.set_show_mode("show").unwrap();
    assert!(h.app.visible);
    h.app.apply_tablet_state(false, true, false, true);
    assert!(!h.app.visible);
    h.app.set_show_mode("show").unwrap();
    assert!(h.app.visible);
    h.app.apply_tablet_state(true, true, true, false);
    h.app.tick(1_000);
    assert!(h.app.visible);
    h.app.apply_tablet_state(false, true, false, true);
    assert!(!h.app.visible);
    h.app.apply_tablet_state(false, false, true, false);
    assert!(!h.app.visible);
}

#[test]
fn auto_mode_follows_text_focus_fullscreen_and_override_edges() {
    let mut h = harness(
        "automode",
        Some(r#"{"enabled":true,"showMode":"auto"}"#),
        vec![MonitorInfo {
            width: 1440.0,
            height: 900.0,
            transform: 0,
            scale: 1.0,
        }],
    );
    h.app.start();
    h.probe.borrow_mut().active = Some(ActiveWindowInfo {
        fullscreen: false,
        class: "  KitTy  ".to_string(),
    });
    h.app.apply_tablet_state(true, true, true, false);
    h.app.tick(500);
    assert!(h.app.visible);
    assert!(h.app.next_deadline().is_some());
    h.probe.borrow_mut().active = Some(ActiveWindowInfo {
        fullscreen: false,
        class: "mpv".to_string(),
    });
    h.app.tick(1_500);
    assert!(!h.app.visible);
    h.probe.borrow_mut().active = Some(ActiveWindowInfo {
        fullscreen: true,
        class: "firefox".to_string(),
    });
    h.app.tick(2_500);
    assert!(!h.app.visible);
    h.app.set_show_mode("hide").unwrap();
    assert_eq!(h.app.next_deadline(), None);

    h.app.set_show_mode("auto").unwrap();
    h.app.apply_tablet_state(false, true, false, true);
    h.app.set_tablet_override("on").unwrap();
    assert_eq!(
        h.app.tablet_info(),
        "override=on switch=false tilted=false tablet=yes"
    );
    h.app.tick(h.app.now_ms + 500);
    h.probe.borrow_mut().active = Some(ActiveWindowInfo {
        fullscreen: false,
        class: "kitty".to_string(),
    });
    h.app.tick(h.app.now_ms + 1_000);
    assert!(h.app.visible);
    h.app.set_tablet_override("off").unwrap();
    assert!(!h.app.visible);
    h.app.set_tablet_override("auto").unwrap();
    assert_eq!(
        h.app.tablet_info(),
        "override=auto switch=false tilted=false tablet=no"
    );
}

#[test]
fn modifiers_text_and_actions_emit_expected_keys() {
    let mut h = harness("keys", Some(r#"{"enabled":true}"#), vec![]);
    assert!(h.app.press_label("a", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:a"]);
    assert!(h.app.press_label("⇧", 1440.0));
    assert!(h.app.shift);
    assert!(!h.app.caps);
    assert!(h.app.press_label("1", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:exclam", "key:space"]);
    assert!(!h.app.shift);
    assert!(h.app.press_label("⇪", 1440.0));
    assert!(h.app.caps);
    assert!(!h.app.shift);
    assert!(h.app.press_label("a", 1440.0));
    assert!(h.app.press_label("1", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:A", "key:exclam", "key:space"]);
    assert!(h.app.caps);
    assert!(h.app.press_label("⇧", 1440.0));
    assert!(h.app.shift);
    assert!(!h.app.caps);
    assert!(h.app.press_label("a", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:A"]);
    assert!(!h.app.shift);
    assert!(h.app.press_label(".", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:period", "key:space"]);
    assert!(h.app.press_label(",", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:comma", "key:space"]);
    assert!(h.app.press_label("123", 1440.0));
    assert!(h.app.symbols);
    assert!(h.app.press_label("!", 1440.0));
    assert_eq!(drain_log(&h.log), vec!["key:exclam", "key:space"]);
    assert!(h.app.press_label("abc", 1440.0));
    assert!(!h.app.symbols);
    assert!(!h.app.emoji);

    h.app
        .press_key(&key_def(None, Some(KeyAction::Emoji), None, false));
    assert!(h.app.emoji);
    assert!(!h.app.symbols);
    h.app
        .press_key(&key_def(None, Some(KeyAction::Symbols), None, false));
    assert!(h.app.symbols);
    assert!(!h.app.emoji);
    h.app
        .press_key(&key_def(None, Some(KeyAction::Letters), None, false));
    assert!(!h.app.symbols);
    assert!(!h.app.emoji);
    h.app.press_key(&key_def(None, None, Some("😀"), false));
    assert_eq!(drain_log(&h.log), vec!["text:😀"]);
    h.app.swipe_key("exclam");
    h.app.gap_tap();
    assert_eq!(drain_log(&h.log), vec!["key:exclam", "key:space"]);
    h.app
        .press_key(&key_def(None, Some(KeyAction::Enter), None, false));
    h.app
        .press_key(&key_def(None, Some(KeyAction::Tab), None, false));
    assert_eq!(drain_log(&h.log), vec!["key:Return", "key:Tab"]);
    assert_eq!(h.app.layout, Layout::Standard);
    h.app
        .press_key(&key_def(None, Some(KeyAction::Layout), None, false));
    assert_eq!(h.app.layout, Layout::Thumbs);
    h.app.show_keyboard();
    assert!(h.app.visible);
    h.app
        .press_key(&key_def(None, Some(KeyAction::Hide), None, false));
    assert!(!h.app.visible);
}

#[test]
fn repeat_runs_after_delay_stops_on_release_and_hide() {
    let mut h = harness(
        "repeat",
        Some(r#"{"enabled":true,"repeat":{"delayMs":100,"rateHz":10}}"#),
        vec![],
    );
    let space = key_def(None, Some(KeyAction::Space), None, true);
    h.app.press_key(&space);
    assert_eq!(drain_log(&h.log), vec!["key:space"]);
    assert_eq!(h.app.repeat.phase(), RepeatPhase::Delay);
    assert_eq!(
        h.app.repeat_info(),
        "phase=delay keysym=space delayMs=100 rateHz=10"
    );
    h.app.tick(99);
    assert!(drain_log(&h.log).is_empty());
    h.app.tick(100);
    assert_eq!(drain_log(&h.log), vec!["key:space"]);
    assert_eq!(h.app.repeat.phase(), RepeatPhase::Repeat);
    h.app.tick(200);
    assert_eq!(drain_log(&h.log), vec!["key:space"]);
    h.app.release_key();
    assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
    h.app.tick(300);
    assert!(drain_log(&h.log).is_empty());

    h.app
        .press_key(&key_def(None, Some(KeyAction::Backspace), None, true));
    assert_eq!(drain_log(&h.log), vec!["key:BackSpace"]);
    h.app.hide_keyboard();
    assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
    h.app.tick(400);
    assert!(drain_log(&h.log).is_empty());
}

#[test]
fn pointer_and_touch_input_drive_key_actions_and_stop_repeat() {
    let mut h = harness("inputs", Some(r#"{"enabled":true}"#), vec![]);
    let frame = h.app.frame(1440.0).unwrap();
    let key = frame.find_label("a").unwrap();
    let point = Point::new(key.rect.x + 4.0, key.rect.y + 4.0);
    h.app.handle_input_event(
        &InputEvent::PointerDown {
            point,
            button: PointerButton::Left,
            source: tinshell_ui::InputSource::Pointer,
        },
        &frame,
    );
    assert_eq!(drain_log(&h.log), vec!["key:a"]);
    h.app.handle_input_event(
        &InputEvent::PointerUp {
            point,
            button: PointerButton::Left,
            source: tinshell_ui::InputSource::Pointer,
        },
        &frame,
    );
    let space = frame
        .keys
        .iter()
        .find(|placement| placement.key.action == Some(KeyAction::Space))
        .unwrap();
    let space_point = Point::new(space.rect.x + 4.0, space.rect.y + 4.0);
    h.app.touch_down(1, space_point, &frame);
    assert_eq!(drain_log(&h.log), vec!["key:space"]);
    assert_eq!(h.app.repeat.phase(), RepeatPhase::Delay);
    h.app.touch_up(1, space_point, &frame);
    assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
    assert!(h.app.render_view(1440.0).pressed.is_empty());
    assert!(h.log.borrow().is_empty());
}

#[test]
fn window_events_drive_touches_pointers_and_cancel_releases() {
    let mut h = harness("window-events", Some(r#"{"enabled":true}"#), vec![]);
    let window = tinshell_app::WindowId(1);
    assert!(h.app.handle_window_event(&WindowEvent::Configure {
        window,
        width: 1440,
        height: 320,
    }));
    let frame = h.app.frame(1440.0).unwrap();
    let offset = (320.0 - frame.height).max(0.0);
    let key = frame.find_label("a").unwrap();
    let point = Point::new(key.rect.x + 4.0, key.rect.y + 4.0 + offset);
    assert!(h.app.handle_window_event(&WindowEvent::Touch {
        window,
        phase: TouchPhase::Down,
        id: 3,
        x: point.x,
        y: point.y,
    }));
    assert_eq!(drain_log(&h.log), vec!["key:a"]);
    assert!(h.app.handle_window_event(&WindowEvent::Touch {
        window,
        phase: TouchPhase::Up,
        id: 3,
        x: point.x,
        y: point.y,
    }));
    let motion = WindowEvent::Pointer {
        window,
        kind: PointerKind::Motion,
        source: tinshell_app::InputSource::Pointer,
        x: point.x,
        y: point.y,
        modifiers: Default::default(),
        serial: None,
    };
    assert!(h.app.handle_window_event(&motion));
    assert!(h.app.render_view(1440.0).hovered.is_some());
    assert!(h.app.handle_window_event(&WindowEvent::Pointer {
        window,
        kind: PointerKind::Press(0x110),
        source: tinshell_app::InputSource::Pointer,
        x: point.x,
        y: point.y,
        modifiers: Default::default(),
        serial: None,
    }));
    assert_eq!(drain_log(&h.log), vec!["key:a"]);
    assert!(h.app.handle_window_event(&WindowEvent::Pointer {
        window,
        kind: PointerKind::Release(0x110),
        source: tinshell_app::InputSource::Pointer,
        x: point.x,
        y: point.y,
        modifiers: Default::default(),
        serial: None,
    }));
    let space = frame
        .keys
        .iter()
        .find(|placement| placement.key.action == Some(KeyAction::Space))
        .unwrap();
    let space_point = Point::new(space.rect.x + 4.0, space.rect.y + 4.0 + offset);
    assert!(h.app.handle_window_event(&WindowEvent::Touch {
        window,
        phase: TouchPhase::Down,
        id: 4,
        x: space_point.x,
        y: space_point.y,
    }));
    assert_eq!(h.app.repeat.phase(), RepeatPhase::Delay);
    assert!(h.app.handle_window_event(&WindowEvent::Touch {
        window,
        phase: TouchPhase::Cancel,
        id: 4,
        x: space_point.x,
        y: space_point.y,
    }));
    assert_eq!(h.app.repeat.phase(), RepeatPhase::None);
    let key_event = WindowEvent::Key {
        window,
        keycode: 0,
        keysym: Some(u32::from('b')),
        utf8: Some("b".into()),
        pressed: true,
        modifiers: tinshell_app::KeyModifiers::default(),
    };
    assert!(h.app.handle_window_event(&key_event));
    assert!(!drain_log(&h.log).iter().any(|line| line == "key:b"));
}

#[test]
fn resize_keeps_input_region_on_configured_surface_until_configure() {
    let mut h = harness(
        "resize-region",
        Some(r#"{"enabled":true}"#),
        vec![MonitorInfo {
            width: 1440.0,
            height: 900.0,
            transform: 0,
            scale: 1.0,
        }],
    );
    h.app.start();
    h.app.show_keyboard();
    let window = tinshell_app::WindowId(1);
    let standard = h.app.frame(1440.0).unwrap();
    assert!(h.app.handle_window_event(&WindowEvent::Configure {
        window,
        width: 1440,
        height: standard.height as u32,
    }));
    let initial = h.app.window_bindings();
    assert_eq!(
        initial[0].input_region.as_ref().unwrap().rects()[0].height,
        standard.height as i32
    );
    h.app.monitor_width = 6000.0;
    let resized = h.app.frame(1440.0).unwrap();
    assert_ne!(resized.height, standard.height);
    let pending = h.app.window_bindings();
    match &pending[0].spec.kind {
        tinshell_window::WindowKind::Layer(layer) => {
            assert_eq!(
                layer.height,
                tinshell_window::SurfaceDimension::Px(resized.height as u32)
            );
        }
        _ => panic!("expected keyboard layer window"),
    }
    assert_eq!(
        pending[0].input_region, initial[0].input_region,
        "input region must stay on the configured surface until configure"
    );
    assert!(h.app.handle_window_event(&WindowEvent::Configure {
        window,
        width: 1440,
        height: resized.height as u32,
    }));
    let settled = h.app.window_bindings();
    let rect = settled[0].input_region.as_ref().unwrap().rects()[0];
    assert_eq!(rect.y, 0);
    assert_eq!(rect.height, resized.height as i32);
    assert_eq!(rect.width, 1440);
}

#[test]
fn taller_configured_surface_anchors_input_region_to_the_panel() {
    let mut h = harness(
        "taller-surface",
        Some(r#"{"enabled":true}"#),
        vec![MonitorInfo {
            width: 1440.0,
            height: 900.0,
            transform: 0,
            scale: 1.0,
        }],
    );
    h.app.start();
    h.app.show_keyboard();
    let frame = h.app.frame(1440.0).unwrap();
    let surface_height = frame.height + 64.0;
    assert!(h.app.handle_window_event(&WindowEvent::Configure {
        window: tinshell_app::WindowId(1),
        width: 1440,
        height: surface_height as u32,
    }));
    let bindings = h.app.window_bindings();
    let rect = bindings[0].input_region.as_ref().unwrap().rects()[0];
    assert_eq!(rect.y, 64);
    assert_eq!(rect.height, frame.height as i32);
    let rendered = h
        .app
        .render_window("keyboard", 1440, surface_height as u32, 1.0)
        .unwrap();
    assert_eq!(rendered.height(), surface_height as i32);
}

#[test]
fn service_hooks_tick_repeat_and_drain_tablet_stream() {
    let (dir, env) = test_env("hooks-tick");
    fs::create_dir_all(&env.paths.config_dir).unwrap();
    fs::write(
        env.paths.config_file("keyboard"),
        r#"{"enabled":true,"repeat":{"delayMs":50,"rateHz":20}}"#,
    )
    .unwrap();
    let log = Rc::new(RefCell::new(Vec::new()));
    let daemon = Rc::new(RefCell::new(false));
    let probe = Rc::new(RefCell::new(ProbeState::default()));
    let backend = RecordingBackend {
        log: Rc::clone(&log),
        daemon: Rc::clone(&daemon),
    };
    let mut app = KeyboardApp::mount_with(
        env,
        &[],
        Box::new(backend),
        Box::new(StubProbe(Rc::clone(&probe))),
    )
    .unwrap();
    app.tablet_stream_started = true;
    let sender = app.tablet_lines_tx.clone();
    let registry = app.register_commands();
    let mut service = Service::new(app, registry).unwrap();
    KeyboardApp::attach_service_hooks(&mut service);
    let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wake_flag = Arc::clone(&woke);
    service.state.attach_wake_notifier(Arc::new(move || {
        wake_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    }));

    let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
    assert!(
        service.next_deadline_ms().is_none(),
        "idle enabled keyboard kept a poll deadline"
    );
    sender.send("SW:1 TRUST:1 TILT:1 LU:0".to_string()).unwrap();
    let _ = service
        .poll(Some(std::time::Duration::from_millis(10)))
        .unwrap();
    assert!(service.state.tablet.state().switch);
    assert!(
        service.next_deadline_ms().unwrap() >= 400,
        "tablet edge armed a 100 ms poll deadline"
    );
    service.state.tablet_wake.signal();
    assert!(woke.load(std::sync::atomic::Ordering::SeqCst));

    drain_log(&log);
    let space = key_def(None, Some(KeyAction::Space), None, true);
    service.state.press_key(&space);
    let started = std::time::Instant::now();
    while log.borrow().len() < 2 && started.elapsed() < std::time::Duration::from_secs(2) {
        let _ = service
            .poll(Some(std::time::Duration::from_millis(20)))
            .unwrap();
    }
    assert!(log.borrow().len() >= 2);
    service.state.shutdown();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn shared_tablet_stream_edges_and_overrides_update_visibility() {
    let mut h = harness(
        "stream-edges",
        Some(r#"{"enabled":true,"showMode":"auto"}"#),
        vec![MonitorInfo {
            width: 1440.0,
            height: 900.0,
            transform: 0,
            scale: 1.0,
        }],
    );
    h.app.start();
    h.probe.borrow_mut().active = Some(ActiveWindowInfo {
        fullscreen: false,
        class: "kitty".to_string(),
    });
    let reading = tinshell_applets::domains::tablet::HelperReading {
        sw: true,
        trusted: true,
        tilted: true,
        landscape_upright: false,
    };
    assert_eq!(
        tablet_line_from_reading(&reading),
        "SW:1 TRUST:1 TILT:1 LU:0"
    );
    let sender = h.app.tablet_lines_tx.clone();
    sender.send(tablet_line_from_reading(&reading)).unwrap();
    h.app.poll_tablet_stream();
    assert!(h.app.tablet.state().switch);
    assert!(!h.app.visible);
    h.app.tick(499);
    assert!(!h.app.visible);
    h.app.tick(500);
    assert!(h.app.visible);

    sender.send("SW:0 TRUST:1 TILT:0 LU:1".to_string()).unwrap();
    h.app.tick(600);
    assert!(!h.app.tablet.effective_tablet());
    assert!(!h.app.visible);

    h.app.set_tablet_override("on").unwrap();
    h.app.tick(1_100);
    assert!(h.app.visible);
    h.app.set_tablet_override("off").unwrap();
    assert!(!h.app.visible);
    h.app.set_tablet_override("auto").unwrap();
    assert_eq!(
        h.app.tablet_info(),
        "override=auto switch=false tilted=false tablet=no"
    );
}

#[test]
fn tablet_watchdog_registers_once_and_releases_the_shared_subscription() {
    let (dir, env) = test_env("watchdog-refcount");
    fs::create_dir_all(&env.paths.config_dir).unwrap();
    fs::write(env.paths.config_file("keyboard"), r#"{"enabled":true}"#).unwrap();
    let log = Rc::new(RefCell::new(Vec::new()));
    let daemon = Rc::new(RefCell::new(false));
    let probe = Rc::new(RefCell::new(ProbeState::default()));
    let backend = RecordingBackend {
        log: Rc::clone(&log),
        daemon: Rc::clone(&daemon),
    };
    let mut app = KeyboardApp::mount_with(
        env,
        &[],
        Box::new(backend),
        Box::new(StubProbe(Rc::clone(&probe))),
    )
    .unwrap();
    assert!(app.start_tablet_watchdog());
    assert!(app.tablet_stream_started);
    assert!(app.tablet_subscription.is_some());
    assert!(app.start_tablet_watchdog());
    assert!(app.tablet_subscription.is_some());
    app.shutdown();
    assert!(!app.tablet_stream_started);
    assert!(app.tablet_subscription.is_none());
    assert!(app.start_tablet_watchdog());
    assert!(app.tablet_subscription.is_some());
    app.shutdown();
    let _ = fs::remove_dir_all(dir);
}
