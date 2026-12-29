use super::*;
use crate::notifd::{ClosedReason, DaemonSignal};
use crate::persistence::MemoryPersistence;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tinshell_app::AppIdentity;
use tinshell_app::localtime::now_ms;
use tinshell_paths::{MapEnv, Paths};
use tinshell_test_support::ShortTempDir;
use tinshell_ui::{Key, Modifiers};

fn test_env(name: &str) -> (AppEnv, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-notifications-app-{}-{name}",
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
    (
        AppEnv {
            identity: AppIdentity::development("notifications", "notifications"),
            paths,
        },
        dir,
    )
}

struct PrivateBus {
    child: std::process::Child,
    _dir: ShortTempDir,
    address: String,
}

impl PrivateBus {
    fn start(name: &str) -> Self {
        use std::io::{BufRead, BufReader};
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
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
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
        Self {
            child,
            _dir: dir,
            address: printed,
        }
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn restored_entry(id: u32, summary: &str, urgency: Urgency, time: i64) -> NotificationEntry {
    NotificationEntry {
        id,
        app_name: "Chat".into(),
        app_icon: String::new(),
        desktop_entry: None,
        summary: summary.into(),
        body: "body".into(),
        urgency,
        live: true,
        time,
        actions: vec![],
        hints: Default::default(),
        image: None,
        resident: false,
        transient: false,
        expire_timeout: -1,
        sender: None,
        category: None,
        sound_name: None,
        sound_file: None,
        suppress_sound: false,
        x: 0,
        y: 0,
    }
}

#[test]
fn mount_migrates_removed_keys_and_legacy_dnd_then_seeds_restored_entries() {
    let (env, dir) = test_env("migrate");
    let config_path = env.paths.config_file("notifications");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{
  "centre": {"width": 480, "minHeight": 200, "maxHeight": 640, "height": 600},
  "appearance": {"bodyImageWidth": 200, "bodyImageHeight": 100},
  "popup": {"timeout": 12, "timeoutLow": 6},
  "dnd": {"enabled": true}
}
"#,
    )
    .unwrap();
    let restored = vec![
        restored_entry(5, "older", Urgency::Low, 1_000),
        restored_entry(6, "critical", Urgency::Critical, 2_000),
    ];
    let persistence = MemoryPersistence::new(restored);
    let app = NotificationsApp::mount_with(env, &[], Box::new(persistence), 10_000).unwrap();
    assert!(app.dnd());
    assert!(app.state.store.path().exists());
    assert!(app.state.dnd_enabled());
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert!(document.get("dnd").is_none());
    assert!(document["centre"].get("height").is_none());
    assert!(document["appearance"].get("bodyImageWidth").is_none());
    assert!(document["appearance"].get("bodyImageHeight").is_none());
    assert_eq!(document["popup"]["timeout"], json!(12));
    assert_eq!(document["centre"]["minHeight"], json!(200));
    let mut reloaded = app.config.clone();
    assert!(reloaded.reload().is_ok());
    assert!(app.store.popup_ids().is_empty());
    let history: Vec<u32> = app.store.history().iter().map(|e| e.id).collect();
    assert_eq!(history, vec![6, 5]);
    assert_eq!(app.store.next_id(), 6);
    assert_eq!(app.store.expiry_deadline(5), Some(16_000));
    assert_eq!(app.store.expiry_deadline(6), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_hooks_poll_daemon_and_expire_popups_on_deadline() {
    let (env, dir) = test_env("hooks");
    let base = now_ms() - 14_990;
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
            .unwrap();
    let accepted = app.accept_notification(NotificationInput::new("chat", "one", "body"), base);
    assert!(app.store.live_entry(accepted.id).is_some());
    let registry = app.register_commands();
    let mut service = Service::new(app, registry).unwrap();
    NotificationsApp::attach_service_hooks(&mut service);
    let started = std::time::Instant::now();
    let deadline = started + std::time::Duration::from_secs(2);
    while service.state.store.live_entry(accepted.id).is_some()
        && std::time::Instant::now() < deadline
    {
        let _ = service
            .poll(Some(std::time::Duration::from_millis(20)))
            .unwrap();
    }
    assert!(service.state.store.live_entry(accepted.id).is_none());
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    let _ = std::fs::remove_dir_all(dir);
}

fn urgency_input(summary: &str, urgency: u8) -> NotificationInput {
    let mut input = NotificationInput::new("chat", summary, "body");
    input
        .hints
        .insert("urgency".to_string(), HintValue::Byte(urgency));
    input
}

#[test]
fn service_tick_at_expires_popups_by_tier_and_runs_exit_transitions() {
    let (env, dir) = test_env("tick-tiers");
    let base = 1_000_000;
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
            .unwrap();
    let normal = app.accept_notification(urgency_input("normal", 1), base);
    let low = app.accept_notification(urgency_input("low", 0), base);
    let critical = app.accept_notification(urgency_input("critical", 2), base);
    app.service_tick_at(100, base);
    assert_eq!(
        app.next_deadline_wall_ms_at(base as u64),
        Some((base + 16) as u64)
    );
    app.service_tick_at(200, base + 240);
    assert_eq!(
        app.next_deadline_wall_ms_at((base + 240) as u64),
        Some((base + 8_000) as u64)
    );
    app.service_tick_at(300, base + 7_999);
    assert!(app.store.live_entry(low.id).is_some());
    app.service_tick_at(400, base + 8_000);
    assert!(app.store.live_entry(low.id).is_none());
    assert_eq!(app.popups.exiting_ids(), vec![low.id]);
    app.service_tick_at(500, base + 8_239);
    assert_eq!(app.popups.exiting_ids(), vec![low.id]);
    app.service_tick_at(600, base + 8_240);
    assert!(app.popups.exiting_ids().is_empty());
    assert!(app.store.live_entry(normal.id).is_some());
    assert!(app.store.live_entry(critical.id).is_some());
    app.service_tick_at(700, base + 14_999);
    assert!(app.store.live_entry(normal.id).is_some());
    app.service_tick_at(800, base + 15_000);
    assert!(app.store.live_entry(normal.id).is_none());
    app.service_tick_at(900, base + 15_240);
    assert!(app.popups.exiting_ids().is_empty());
    assert!(app.store.live_entry(critical.id).is_some());
    assert!(app.store.popup_ids().contains(&critical.id));
    assert_eq!(app.next_deadline_wall_ms_at((base + 15_240) as u64), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_tick_at_honours_dnd_centre_gate_and_replacement_timers() {
    let (env, dir) = test_env("tick-gates");
    let base = 2_000_000;
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
            .unwrap();
    app.set_dnd(true);
    let suppressed = app.accept_notification(urgency_input("dnd", 1), base);
    assert!(!suppressed.popup_shown);
    assert_eq!(app.store.expiry_deadline(suppressed.id), None);
    let critical = app.accept_notification(urgency_input("critical", 2), base);
    assert!(critical.popup_shown);
    assert_eq!(app.store.expiry_deadline(critical.id), None);
    app.service_tick_at(1_000, base + 60_000);
    assert!(app.store.live_entry(suppressed.id).is_some());
    assert!(app.store.live_entry(critical.id).is_some());
    app.set_dnd(false);
    app.centre_visible = true;
    let centred = app.accept_notification(urgency_input("centre", 1), base + 60_000);
    assert!(!centred.popup_shown);
    assert_eq!(app.store.expiry_deadline(centred.id), None);
    app.service_tick_at(1_500, base + 90_000);
    assert!(app.store.live_entry(centred.id).is_some());
    app.centre_visible = false;
    let first = app.accept_notification(urgency_input("repeat", 1), base + 90_000);
    app.service_tick_at(2_000, base + 100_000);
    assert!(app.store.live_entry(first.id).is_some());
    let mut repeat = urgency_input("repeat-updated", 1);
    repeat.replaces_id = first.id;
    let replaced = app.accept_notification(repeat, base + 100_000);
    assert!(replaced.replaced);
    assert_eq!(replaced.id, first.id);
    assert_eq!(
        app.store.expiry_deadline(first.id),
        Some((base + 115_000) as u64)
    );
    app.service_tick_at(2_100, base + 114_999);
    assert!(app.store.live_entry(first.id).is_some());
    app.service_tick_at(2_200, base + 115_000);
    assert!(app.store.live_entry(first.id).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_tick_at_survives_a_monotonic_pause_across_suspend() {
    let (env, dir) = test_env("tick-suspend");
    let base_wall = 1_800_000_000_000i64;
    let base_runtime = 1_000u64;
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base_wall)
            .unwrap();
    app.service_tick_at(base_runtime, base_wall);
    let wall_after = base_wall + 3_600_000;
    let runtime_after = base_runtime + 50;
    let accepted = app.accept_notification(urgency_input("after-suspend", 1), wall_after);
    assert_eq!(
        app.store.expiry_deadline(accepted.id),
        Some((wall_after + 15_000) as u64)
    );
    app.service_tick_at(runtime_after + 14_999, wall_after + 14_999);
    assert!(app.store.live_entry(accepted.id).is_some());
    app.service_tick_at(runtime_after + 15_000, wall_after + 15_000);
    assert!(app.store.live_entry(accepted.id).is_none());
    let offset = app.wall_offset_ms.unwrap();
    assert_eq!(
        offset,
        wall_after + 15_000 - (runtime_after + 15_000) as i64
    );
    let second = app.accept_notification(urgency_input("next", 1), wall_after + 15_000);
    assert_eq!(
        app.store.expiry_deadline(second.id),
        Some((wall_after + 30_000) as u64)
    );
    assert_eq!(
        wall_deadline_to_monotonic((wall_after + 30_000) as u64, offset),
        runtime_after + 30_000
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mount_without_attach_has_no_bus_and_poll_is_a_noop() {
    let (env, dir) = test_env("no-bus");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    assert!(!app.daemon_attached());
    assert!(!app.poll_daemon(0).unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stored_dnd_wins_over_legacy_config_value() {
    let (env, dir) = test_env("dnd-wins");
    let config_path = env.paths.config_file("notifications");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        "{\n  \"dnd\": {\n    \"enabled\": true\n  }\n}\n",
    )
    .unwrap();
    let mut state = NotificationsState::open(&env.paths);
    assert!(state.set_dnd_enabled(false));
    let app = NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
        .unwrap();
    assert!(!app.dnd());
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert!(document.get("dnd").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn expiry_dismiss_forget_and_close_all_update_persistence() {
    let (env, dir) = test_env("persist");
    let persistence = MemoryPersistence::default();
    let mut app = NotificationsApp::mount_with(env, &[], Box::new(persistence), 1_000).unwrap();
    let first = app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
    assert_eq!(app.persistence.load().len(), 1);
    assert!(app.expire_due(15_000).is_empty());
    assert_eq!(app.expire_due(16_000), vec![first.id]);
    assert!(app.persistence.load().is_empty());
    let signals = app.store.take_signals();
    assert_eq!(
        signals.first(),
        Some(&DaemonSignal::NotificationClosed {
            id: first.id,
            reason: ClosedReason::Expired
        })
    );
    let second = app.accept_notification(NotificationInput::new("chat", "two", "body"), 20_000);
    assert_eq!(app.persistence.load().len(), 1);
    assert!(app.dismiss(second.id));
    assert!(app.persistence.load().is_empty());
    assert_eq!(app.store.history().len(), 2);
    let third = app.accept_notification(NotificationInput::new("chat", "three", "body"), 30_000);
    assert!(app.forget(third.id));
    assert!(app.persistence.load().is_empty());
    assert_eq!(app.store.history().len(), 2);
    app.close_all();
    assert!(app.store.history().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[derive(Default)]
struct RecordingSpawner {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
}

impl crate::actions::ActionSpawner for RecordingSpawner {
    fn spawn_detached(&self, argv: &[String]) -> Result<(), String> {
        self.calls.lock().unwrap().push(argv.to_vec());
        Ok(())
    }
}

#[test]
fn screenshot_actions_route_preview_and_annotate_detached() {
    use tinshell_services::NotificationAction;
    let (env, dir) = test_env("screenshot-actions");
    let router = dir.join("home/.local/bin/tinshell-route");
    std::fs::create_dir_all(router.parent().unwrap()).unwrap();
    std::fs::write(&router, "#!/bin/sh\n").unwrap();
    let router = router.to_string_lossy().into_owned();
    let spawner = Arc::new(RecordingSpawner::default());
    let calls = spawner.calls.clone();
    let mut app = NotificationsApp::mount_with_spawner(
        env,
        &[],
        Box::new(MemoryPersistence::default()),
        1_000,
        spawner,
    )
    .unwrap();
    let image = dir.join("shot.png");
    let path = image.to_string_lossy().into_owned();
    for (action, expected) in [
        (
            "annotate",
            vec![
                router.clone(),
                "annotate".to_string(),
                "open".to_string(),
                path.clone(),
            ],
        ),
        (
            "preview",
            vec![
                router.clone(),
                "media".to_string(),
                "new".to_string(),
                path.clone(),
            ],
        ),
    ] {
        let mut input = NotificationInput::new("ScreenGrab", "Screenshot saved", &path);
        input.actions.push(NotificationAction {
            id: "annotate".into(),
            label: "Annotate".into(),
        });
        input.actions.push(NotificationAction {
            id: "preview".into(),
            label: "Preview".into(),
        });
        let accepted = app.accept_notification(input, 1_000);
        let entry = app.store.live_entry(accepted.id).unwrap();
        assert_eq!(entry.actions.len(), 2);
        let buttons = crate::card::card_action_buttons(entry, true, &app.style());
        assert_eq!(
            buttons
                .iter()
                .map(|button| button.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Annotate", "Preview"]
        );
        let _ = app.store.take_signals();
        assert_eq!(
            app.invoke(accepted.id, Some(action)),
            InvokeOutcome::HandledInProcess
        );
        assert_eq!(calls.lock().unwrap().last().unwrap(), &expected);
        assert!(app.store.live_entry(accepted.id).is_none());
        let signals = app.store.take_signals();
        assert!(signals.iter().any(|signal| matches!(
            signal,
            crate::notifd::DaemonSignal::NotificationClosed { id, .. } if *id == accepted.id
        )));
        assert!(
            !signals
                .iter()
                .any(|signal| matches!(signal, crate::notifd::DaemonSignal::ActionInvoked { .. }))
        );
    }
    assert_eq!(calls.lock().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn notify_with_action_registers_in_process_handlers() {
    let (env, dir) = test_env("actions");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let annotate_seen = seen.clone();
    let preview_seen = seen.clone();
    let accepted = app.notify_with_action(
        NotifyWithAction {
            summary: "Screenshot saved".into(),
            body: "/tmp/shot.png".into(),
            app_name: "ScreenGrab".into(),
            actions: vec![
                NotifyAction {
                    id: "annotate".into(),
                    label: "Annotate".into(),
                    on_invoke: Box::new(move |body| {
                        annotate_seen
                            .lock()
                            .unwrap()
                            .push(format!("annotate:{body}"));
                    }),
                },
                NotifyAction {
                    id: "preview".into(),
                    label: "Preview".into(),
                    on_invoke: Box::new(move |body| {
                        preview_seen.lock().unwrap().push(format!("preview:{body}"));
                    }),
                },
            ],
        },
        2_000,
    );
    assert_eq!(accepted.id, 1);
    assert_eq!(app.store.popup_ids(), &[1]);
    let entry = app.store.live_entry(1).unwrap();
    assert_eq!(entry.actions.len(), 2);
    assert_eq!(entry.actions[0].id, "annotate");
    assert_eq!(
        app.invoke(1, Some("preview")),
        InvokeOutcome::HandledInProcess
    );
    assert_eq!(
        &*seen.lock().unwrap(),
        &vec!["preview:/tmp/shot.png".to_string()]
    );
    assert!(app.store.live_entry(1).is_none());
    assert!(app.store.popup_ids().is_empty());
    let plain = app.notify(
        SimpleNotification {
            summary: "Hello".into(),
            body: "Body".into(),
            app_name: None,
            urgency: None,
        },
        3_000,
    );
    let entry = app.store.entry(plain.id).unwrap();
    assert_eq!(entry.app_name, "tinshell");
    assert_eq!(entry.urgency, Urgency::Normal);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn centre_keys_route_actions_selection_and_close() {
    let (env, dir) = test_env("centre-keys");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let mut input = NotificationInput::new("chat", "one", "body");
    input.actions.push(NotificationAction {
        id: "open".into(),
        label: "Open".into(),
    });
    app.accept_notification(input, 1_000);
    app.accept_notification(NotificationInput::new("mail", "two", "body"), 2_000);
    app.show_centre();
    assert!(app.centre_visible);
    app.handle_centre_key(Key::Down, Modifiers::default());
    assert_eq!(app.centre.selected_id, Some(2));
    app.handle_centre_key(Key::Down, Modifiers::default());
    assert_eq!(app.centre.selected_id, Some(1));
    app.handle_centre_key(Key::Character('1'), Modifiers::default());
    assert!(app.store.live_entry(1).is_none());
    app.handle_centre_key(Key::Down, Modifiers::default());
    app.handle_centre_key(Key::Delete, Modifiers::default());
    let history_ids: Vec<u32> = app.store.history().iter().map(|entry| entry.id).collect();
    assert_eq!(history_ids, vec![1]);
    app.handle_centre_key(
        Key::Character('d'),
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(app.dnd());
    app.handle_centre_key(
        Key::Character('c'),
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(app.store.history().is_empty());
    app.handle_centre_key(Key::Escape, Modifiers::default());
    assert!(!app.centre_visible);
    let _ = std::fs::remove_dir_all(dir);
}

fn popup_card_rect(app: &mut NotificationsApp) -> (f64, f64, f64, f64) {
    let style = app.style();
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    let frame = app.popups.frame(
        &entries,
        &style,
        now_ms().max(0) as u64,
        app.popup_surface_width,
    );
    let card = frame.cards[0].layout.card;
    (card.x, card.y, card.width, card.height)
}

#[test]
fn popup_pointer_click_swipe_and_secondary_dismiss() {
    let (env, dir) = test_env("popup-pointer");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let window = tinshell_app::WindowId(1);
    let first = app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
    let (x, y, w, h) = popup_card_rect(&mut app);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    app.window_event(
        "popups",
        &WindowEvent::Pointer {
            window,
            kind: PointerKind::Press(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: cx,
            y: cy,
            modifiers: Default::default(),
            serial: None,
        },
    );
    assert!(app.store.live_entry(first.id).is_some());
    app.window_event(
        "popups",
        &WindowEvent::Pointer {
            window,
            kind: PointerKind::Release(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: cx,
            y: cy,
            modifiers: Default::default(),
            serial: None,
        },
    );
    assert!(app.store.live_entry(first.id).is_none());
    assert_eq!(app.store.history().len(), 1);

    let second = app.accept_notification(NotificationInput::new("chat", "two", "body"), 2_000);
    let (x, y, w, h) = popup_card_rect(&mut app);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    app.window_event(
        "popups",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Down,
            id: 1,
            x: cx,
            y: cy,
        },
    );
    app.window_event(
        "popups",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Motion,
            id: 1,
            x: cx + 150.0,
            y: cy,
        },
    );
    assert!(app.popups.swipe.is_some());
    app.window_event(
        "popups",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Up,
            id: 1,
            x: cx + 150.0,
            y: cy,
        },
    );
    assert!(app.store.live_entry(second.id).is_none());

    let third = app.accept_notification(NotificationInput::new("chat", "three", "body"), 3_000);
    let (x, y, w, h) = popup_card_rect(&mut app);
    app.window_event(
        "popups",
        &WindowEvent::Pointer {
            window,
            kind: PointerKind::Press(0x111),
            source: tinshell_app::InputSource::Pointer,
            x: x + w / 2.0,
            y: y + h / 2.0,
            modifiers: Default::default(),
            serial: None,
        },
    );
    assert!(app.store.live_entry(third.id).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

fn popup_action_point(app: &mut NotificationsApp) -> (f64, f64) {
    let style = app.style();
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    let now = now_ms().max(0) as u64;
    let frame = app
        .popups
        .frame(&entries, &style, now, app.popup_surface_width);
    let action = frame.cards[0].layout.actions[0].rect;
    (
        action.x + action.width / 2.0,
        action.y + action.height / 2.0,
    )
}

#[test]
fn popup_action_buttons_act_on_release_not_press() {
    use tinshell_services::NotificationAction;
    let (env, dir) = test_env("popup-action-release");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let mut input = NotificationInput::new("chat", "action", "body");
    input.actions.push(NotificationAction {
        id: "open".into(),
        label: "Open".into(),
    });
    let accepted = app.accept_notification(input, 1_000);
    let (x, y) = popup_action_point(&mut app);
    let window = tinshell_app::WindowId(1);
    let pointer = |kind: PointerKind, x: f64| WindowEvent::Pointer {
        window,
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    app.window_event("popups", &pointer(PointerKind::Press(0x110), x));
    assert!(
        app.store.take_signals().is_empty(),
        "press must not invoke an action"
    );
    assert!(app.store.live_entry(accepted.id).is_some());
    app.window_event("popups", &pointer(PointerKind::Motion, x + 60.0));
    app.window_event("popups", &pointer(PointerKind::Release(0x110), x + 60.0));
    assert!(app.store.take_signals().is_empty());
    assert!(app.store.live_entry(accepted.id).is_some());
    app.window_event("popups", &pointer(PointerKind::Press(0x110), x));
    app.window_event("popups", &pointer(PointerKind::Release(0x110), x));
    let signals = app.store.take_signals();
    assert!(signals.iter().any(|signal| matches!(
        signal,
        crate::notifd::DaemonSignal::ActionInvoked { id, action_key }
            if *id == accepted.id && action_key == "open"
    )));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn popup_animation_deadlines_combine_with_expiry_and_stop_when_settled() {
    let (env, dir) = test_env("popup-deadlines");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let mut critical = NotificationInput::new("chat", "sticky", "body");
    critical
        .hints
        .insert("urgency".to_string(), HintValue::Byte(2));
    app.accept_notification(critical, 1_000);
    assert_eq!(app.next_deadline_wall_ms_at(1_000), Some(1_016));
    assert_eq!(app.next_deadline_wall_ms_at(1_016), Some(1_032));
    assert_eq!(app.next_deadline_wall_ms_at(1_200), None);
    app.sync_popups(2_000);
    app.store.dismiss(1);
    app.sync_popups(2_000);
    assert_eq!(app.next_deadline_wall_ms_at(2_000), Some(2_016));
    assert_eq!(
        app.next_deadline_wall_ms_at(2_200),
        Some(2_200 + crate::popups::COLLAPSE_LINGER_MS)
    );
    let drop_ms = 2_000 + 200 + crate::popups::COLLAPSE_LINGER_MS as i64;
    app.sync_popups(drop_ms);
    assert_eq!(app.next_deadline_wall_ms_at(drop_ms as u64), None);
    let low = NotificationInput::new("chat", "low", "body");
    app.accept_notification(low, 5_000);
    assert_eq!(app.next_deadline_wall_ms_at(5_000), Some(5_016));
    let _ = std::fs::remove_dir_all(dir);
}

fn surface_pixels(surface: &ImageSurface) -> Vec<u8> {
    surface.flush();
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(data))
        .unwrap();
    bytes
}

#[test]
fn centre_render_cache_reuses_frames_and_invalidates_on_content_change() {
    let (env, dir) = test_env("centre-cache");
    let base = now_ms();
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
            .unwrap();
    app.show_centre();
    let bindings = app.window_bindings();
    let binding = bindings
        .iter()
        .find(|binding| binding.key == "centre")
        .expect("centre binding");
    let layer = match &binding.spec.kind {
        tinshell_window::WindowKind::Layer(layer) => layer,
        other => panic!("unexpected spec {other:?}"),
    };
    let width = match layer.width {
        SurfaceDimension::Px(width) => width,
        _ => panic!("centre width must be explicit"),
    };
    let height = match layer.height {
        SurfaceDimension::Px(height) => height,
        _ => panic!("centre height must be explicit"),
    };
    assert_eq!(
        (f64::from(width), f64::from(height)),
        app.centre.render_size()
    );
    let first = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
    let second = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
    assert_eq!(first, second, "unchanged centre frames reuse cached pixels");

    app.window_event(
        "centre",
        &WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::Motion,
            source: tinshell_app::event::InputSource::Pointer,
            x: 434.0,
            y: 34.0,
            modifiers: Default::default(),
            serial: None,
        },
    );
    let hovered = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
    let repeated = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
    assert_eq!(hovered, repeated, "stationary hover reuses cached frame");
    assert_ne!(hovered, first, "hover changes the centre frame");

    app.set_dnd(true);
    app.sync_centre(base + 10_000);
    let updated = surface_pixels(&app.render_window("centre", width, height, 1.0).unwrap());
    assert_ne!(
        hovered, updated,
        "dnd state change invalidates the centre cache"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_hooks_wake_for_popup_animation_frames() {
    let (env, dir) = test_env("popup-hooks");
    let base = now_ms();
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
            .unwrap();
    let mut critical = NotificationInput::new("chat", "sticky", "body");
    critical
        .hints
        .insert("urgency".to_string(), HintValue::Byte(2));
    app.accept_notification(critical, base);
    let registry = app.register_commands();
    let mut service = Service::new(app, registry).unwrap();
    NotificationsApp::attach_service_hooks(&mut service);
    assert!(service.state.next_deadline_ms().is_some());
    let started = std::time::Instant::now();
    let _ = service
        .poll(Some(std::time::Duration::from_millis(500)))
        .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_millis(150),
        "service did not wake on the popup frame deadline: {:?}",
        started.elapsed()
    );
    let settled = base.max(0) as u64 + 200;
    assert_eq!(service.state.next_deadline_wall_ms_at(settled), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn popup_image_thumbnail_uses_decoded_dimensions_in_live_render() {
    let (env, dir) = test_env("popup-image");
    let fixture = dir.join("artwork.png");
    let bytes = tinshell_ui::HeadlessSurface::render_png(
        tinshell_ui::RenderTarget::new(320.0, 160.0, 1.0),
        |canvas| {
            canvas.fill_rect(
                tinshell_ui::Rect::new(0.0, 0.0, 320.0, 160.0),
                tinshell_ui::Paint::new(0.2, 0.7, 0.3, 1.0),
            );
        },
    )
    .unwrap();
    std::fs::write(&fixture, bytes).unwrap();
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let mut input = NotificationInput::new("chat", "with image", "body");
    input.hints.insert(
        "image-path".to_string(),
        HintValue::String(fixture.to_string_lossy().to_string()),
    );
    let accepted = app.accept_notification(input, 1_000);
    let style = app.style();
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    app.popups.resolve_images(&entries, &style);
    app.popups
        .reconcile(&entries, &style, now_ms().max(0) as u64);
    assert_eq!(app.popups.image_sizes.get(&accepted.id), Some(&(160, 80)));
    let frame = app.popups.frame(
        &entries,
        &style,
        now_ms().max(0) as u64,
        app.popup_surface_width,
    );
    let image = frame.cards[0].layout.body_image.expect("thumbnail box");
    let (expected_w, expected_h) = crate::card::thumbnail_box(160, 80, style.thumbnail_size);
    assert_eq!((image.width, image.height), (expected_w, expected_h));
    let mut with_image = app.render_window("popups", 500, 400, 1.0).unwrap();
    app.popups.image_sizes.clear();
    let mut without_image = app.render_window("popups", 500, 400, 1.0).unwrap();
    assert_ne!(
        with_image.data().unwrap().to_vec(),
        without_image.data().unwrap().to_vec()
    );
    let mut missing = NotificationInput::new("chat", "missing", "body");
    missing.hints.insert(
        "image-path".to_string(),
        HintValue::String(dir.join("missing.png").to_string_lossy().to_string()),
    );
    let missing_accepted = app.accept_notification(missing, 5_000);
    app.sync_popups(5_000);
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    let frame = app
        .popups
        .frame(&entries, &app.style(), 5_000, app.popup_surface_width);
    assert!(
        frame
            .cards
            .iter()
            .find(|card| card.id == missing_accepted.id)
            .unwrap()
            .layout
            .body_image
            .is_none()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn notification_windows_ignore_other_exclusive_zones_and_map_keys() {
    let (env, dir) = test_env("window-specs");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
    app.show_centre();
    let bindings = app.window_bindings();
    let centre = bindings.iter().find(|b| b.key == "centre").unwrap();
    let popups = bindings.iter().find(|b| b.key == "popups").unwrap();
    for binding in [centre, popups] {
        let tinshell_window::WindowKind::Layer(layer) = &binding.spec.kind else {
            panic!("expected layer window");
        };
        assert_eq!(layer.exclusive_zone, -1);
    }
    let window = tinshell_app::WindowId(1);
    app.window_event(
        "centre",
        &WindowEvent::Key {
            window,
            keycode: 0,
            keysym: Some(0xff1b),
            utf8: None,
            pressed: true,
            modifiers: KeyModifiers::default(),
        },
    );
    assert!(!app.centre_visible);
    app.show_centre();
    app.window_event(
        "centre",
        &WindowEvent::Key {
            window,
            keycode: 0,
            keysym: Some(0xffe5),
            utf8: None,
            pressed: true,
            modifiers: KeyModifiers {
                caps_lock: true,
                ..KeyModifiers::default()
            },
        },
    );
    assert!(app.centre_visible);
    app.window_event(
        "centre",
        &WindowEvent::Key {
            window,
            keycode: 0,
            keysym: Some(0xfe20),
            utf8: None,
            pressed: true,
            modifiers: KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
        },
    );
    assert!(app.centre.selected_id.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn popup_layer_uses_top_strip_anchors_with_positive_content_height() {
    let (env, dir) = test_env("popup-layer");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    app.accept_notification(NotificationInput::new("chat", "one", "body"), 1_000);
    let bindings = app.window_bindings();
    let popup = bindings.iter().find(|b| b.key == "popups").unwrap();
    let tinshell_window::WindowKind::Layer(layer) = &popup.spec.kind else {
        panic!("expected layer window");
    };
    assert_eq!(layer.layer, Layer::Overlay);
    assert_eq!(
        layer.anchors,
        Anchors::TOP.union(Anchors::LEFT).union(Anchors::RIGHT)
    );
    assert!(!layer.anchors.contains(Anchors::BOTTOM));
    assert_eq!(layer.keyboard, KeyboardInteractivity::None);
    assert_eq!(layer.exclusive_zone, -1);
    assert_eq!(layer.width, SurfaceDimension::Auto);
    let SurfaceDimension::Px(height) = layer.height else {
        panic!("popup layer height must be explicit");
    };
    let style = app.style();
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    let now = now_ms().max(0) as u64;
    let frame = app
        .popups
        .frame(&entries, &style, now, app.popup_surface_width);
    let expected = app
        .popups
        .layer_surface_height(&entries, &style, now, app.popup_surface_width);
    assert_eq!(height, expected);
    assert!(
        f64::from(height) >= crate::popups::POPUP_MARGIN_TOP + frame.cards[0].layout.card.height
    );
    let expected_blur = crate::popups::popup_blur_region(&frame, style.radius);
    assert!(!expected_blur.is_empty());
    assert_eq!(layer.blur_region, expected_blur);
    let region = popup.input_region.as_ref().unwrap();
    let rect = region.rects()[0];
    assert_eq!(f64::from(rect.width), style.popup_width);
    assert!(rect.y >= 0);
    assert!(rect.y + rect.height <= height as i32);
    let _ = std::fs::remove_dir_all(dir);
}

struct RecordingPresenter {
    next: u32,
    windows: std::collections::BTreeMap<
        tinshell_app::WindowId,
        (
            tinshell_window::WindowSpec,
            Option<tinshell_window::InputRegion>,
        ),
    >,
    destroyed: Vec<tinshell_app::WindowId>,
    presented: Vec<(tinshell_app::WindowId, u32, u32)>,
}

impl RecordingPresenter {
    fn new() -> Self {
        Self {
            next: 0,
            windows: std::collections::BTreeMap::new(),
            destroyed: Vec::new(),
            presented: Vec::new(),
        }
    }

    fn layer_height(&self, id: tinshell_app::WindowId) -> u32 {
        let spec = &self.windows[&id].0;
        let tinshell_window::WindowKind::Layer(layer) = &spec.kind else {
            panic!("expected layer window");
        };
        let SurfaceDimension::Px(height) = layer.height else {
            panic!("expected explicit layer height");
        };
        height
    }

    fn configure_popups(
        &mut self,
        bridge: &mut tinshell_app::WindowBridge,
        app: &mut NotificationsApp,
        width: u32,
    ) -> tinshell_app::WindowId {
        let id = bridge.window_id("popups").expect("popup window");
        let height = self.layer_height(id);
        bridge
            .handle_event(
                self,
                app,
                &WindowEvent::Configure {
                    window: id,
                    width,
                    height,
                },
            )
            .unwrap();
        bridge.present_dirty(self, app).unwrap();
        id
    }
}

impl tinshell_app::WindowPresenter for RecordingPresenter {
    fn create_window(
        &mut self,
        spec: tinshell_window::WindowSpec,
        _scale: i32,
    ) -> Result<tinshell_app::WindowId, tinshell_app::HostError> {
        self.next += 1;
        let id = tinshell_app::WindowId(self.next);
        self.windows.insert(id, (spec, None));
        Ok(id)
    }

    fn present(
        &mut self,
        window: tinshell_app::WindowId,
        surface: &ImageSurface,
    ) -> Result<(), tinshell_app::HostError> {
        self.presented.push((
            window,
            u32::try_from(surface.width()).unwrap(),
            u32::try_from(surface.height()).unwrap(),
        ));
        Ok(())
    }

    fn set_input_region(
        &mut self,
        window: tinshell_app::WindowId,
        region: &tinshell_window::InputRegion,
    ) -> Result<(), tinshell_app::HostError> {
        let entry = self
            .windows
            .get_mut(&window)
            .ok_or(tinshell_app::HostError::UnknownWindow(window))?;
        entry.1 = Some(region.clone());
        Ok(())
    }

    fn set_keyboard_mode(
        &mut self,
        _window: tinshell_app::WindowId,
        _mode: KeyboardInteractivity,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_visible(
        &mut self,
        _window: tinshell_app::WindowId,
        _visible: bool,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn update_window_spec(
        &mut self,
        window: tinshell_app::WindowId,
        spec: &tinshell_window::WindowSpec,
    ) -> Result<bool, tinshell_app::HostError> {
        let entry = self
            .windows
            .get_mut(&window)
            .ok_or(tinshell_app::HostError::UnknownWindow(window))?;
        let (tinshell_window::WindowKind::Layer(old), tinshell_window::WindowKind::Layer(new)) =
            (&entry.0.kind, &spec.kind)
        else {
            return Ok(false);
        };
        if old.namespace != new.namespace
            || old.layer != new.layer
            || old.anchors != new.anchors
            || old.exclusive_zone != new.exclusive_zone
            || old.width != new.width
            || old.height != new.height
        {
            return Ok(false);
        }
        entry.0 = spec.clone();
        Ok(true)
    }

    fn destroy_window(
        &mut self,
        window: tinshell_app::WindowId,
    ) -> Result<(), tinshell_app::HostError> {
        self.windows
            .remove(&window)
            .ok_or(tinshell_app::HostError::UnknownWindow(window))?;
        self.destroyed.push(window);
        Ok(())
    }
}

#[test]
fn popup_layer_stack_tracks_one_two_three_cards_and_removals_through_bridge() {
    let (env, dir) = test_env("popup-bridge-stack");
    let base = now_ms();
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), base)
            .unwrap();
    app.popup_surface_width = 1440.0;
    app.popup_surface_height = 900.0;
    let mut presenter = RecordingPresenter::new();
    let mut bridge = tinshell_app::WindowBridge::new(1.0);
    let spacing = app.style().popup_spacing;

    let first = app.accept_notification(NotificationInput::new("chat", "one", "one line"), base);
    bridge.sync(&mut presenter, &app).unwrap();
    let first_window = presenter.configure_popups(&mut bridge, &mut app, 1440);
    assert_eq!(presenter.layer_height(first_window), 86);
    let region = presenter.windows[&first_window].1.clone().unwrap();
    let rect = region.rects()[0];
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (540, 8, 360, 78));
    assert_eq!(
        presenter.presented.last().copied(),
        Some((first_window, 1440, 86))
    );

    let mut action = NotificationInput::new("chat", "two", "line one\nline two");
    action.actions.push(NotificationAction {
        id: "open".into(),
        label: "Open".into(),
    });
    let second = app.accept_notification(action, base + 1);
    bridge.sync(&mut presenter, &app).unwrap();
    let second_window = bridge.window_id("popups").unwrap();
    assert_ne!(second_window, first_window);
    assert_eq!(presenter.destroyed, vec![first_window]);
    assert_eq!(presenter.layer_height(second_window), 225);
    presenter.configure_popups(&mut bridge, &mut app, 1440);
    assert_eq!(
        presenter.presented.last().copied(),
        Some((second_window, 1440, 225))
    );

    let mut critical = NotificationInput::new(
        "chat",
        "three",
        "A critical notice that stays until dismissed.",
    );
    critical
        .hints
        .insert("urgency".to_string(), HintValue::Byte(2));
    critical.actions.push(NotificationAction {
        id: "default".into(),
        label: "Open settings".into(),
    });
    let third = app.accept_notification(critical, base + 2);
    bridge.sync(&mut presenter, &app).unwrap();
    let third_window = bridge.window_id("popups").unwrap();
    assert_ne!(third_window, second_window);
    assert_eq!(presenter.layer_height(third_window), 332);
    let region = presenter.windows[&third_window].1.clone().unwrap();
    let rect = region.rects()[0];
    assert_eq!(
        (rect.x, rect.y, rect.width, rect.height),
        (540, 8, 360, 324)
    );
    presenter.configure_popups(&mut bridge, &mut app, 1440);
    assert_eq!(
        presenter.presented.last().copied(),
        Some((third_window, 1440, 332))
    );
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    let frame = app
        .popups
        .frame(&entries, &app.style(), base as u64 + 1_000, 1440.0);
    let heights: Vec<f64> = frame
        .cards
        .iter()
        .map(|card| card.layout.card.height)
        .collect();
    assert_eq!(heights, vec![99.0, 131.0, 70.0]);
    for index in 1..frame.cards.len() {
        let previous = frame.cards[index - 1].layout.card;
        let current = frame.cards[index].layout.card;
        assert_eq!(current.y, previous.bottom() + spacing);
    }

    assert!(app.dismiss(second.id));
    bridge.sync(&mut presenter, &app).unwrap();
    let during_exit_window = bridge.window_id("popups").unwrap();
    assert!(
        during_exit_window == third_window || presenter.destroyed.contains(&third_window),
        "window kept or recreated on layer shrink"
    );
    let during_exit_height = presenter.layer_height(during_exit_window);
    assert!((193..=332).contains(&during_exit_height));
    assert_eq!(app.popups.exiting_ids(), vec![second.id]);
    app.popups.tick(u64::MAX);
    bridge.sync(&mut presenter, &app).unwrap();
    let remaining_window = bridge.window_id("popups").unwrap();
    assert_eq!(presenter.layer_height(remaining_window), 193);
    presenter.configure_popups(&mut bridge, &mut app, 1440);
    assert_eq!(
        presenter.presented.last().copied(),
        Some((remaining_window, 1440, 193))
    );
    let entries: Vec<NotificationEntry> = app.store.popup_entries().into_iter().cloned().collect();
    let frame = app
        .popups
        .frame(&entries, &app.style(), base as u64 + 2_000, 1440.0);
    assert_eq!(frame.cards.len(), 2);
    assert_eq!(
        frame.cards[0].layout.card.y,
        crate::popups::POPUP_MARGIN_TOP
    );
    assert_eq!(
        frame.cards[1].layout.card.y,
        frame.cards[0].layout.card.bottom() + spacing
    );
    assert!(app.store.live_entry(first.id).is_some());
    assert!(app.store.live_entry(third.id).is_some());

    app.close_all();
    bridge.sync(&mut presenter, &app).unwrap();
    let closing_window = bridge.window_id("popups").unwrap();
    assert!(
        closing_window == remaining_window || presenter.destroyed.contains(&remaining_window),
        "window kept or recreated while the stack closes"
    );
    assert!(presenter.layer_height(closing_window) <= 193);
    app.popups.tick(u64::MAX);
    bridge.sync(&mut presenter, &app).unwrap();
    assert!(bridge.window_id("popups").is_none());
    assert!(presenter.destroyed.contains(&closing_window));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn centre_touch_taps_controls_and_drags_the_history_list() {
    let (env, dir) = test_env("centre-touch");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    for index in 0..14 {
        app.accept_notification(
            NotificationInput::new("chat", format!("row {index}"), "body"),
            1_000 + i64::from(index) * 100,
        );
    }
    app.show_centre();
    let window = tinshell_app::WindowId(1);
    let (dnd_x, dnd_y) = app.centre.scene_point(434.0, 34.0);
    app.window_event(
        "centre",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Down,
            id: 1,
            x: dnd_x,
            y: dnd_y,
        },
    );
    app.window_event(
        "centre",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Up,
            id: 1,
            x: dnd_x,
            y: dnd_y,
        },
    );
    assert!(app.dnd());
    assert!(app.centre.scroll.max_offset() > 0.0);
    let before = app.centre.scroll.offset;
    let vp = app.centre.viewport;
    let x = vp.x + vp.width / 2.0;
    let y = vp.y + vp.height - 20.0;
    app.window_event(
        "centre",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Down,
            id: 2,
            x,
            y,
        },
    );
    app.window_event(
        "centre",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Motion,
            id: 2,
            x,
            y: y - 120.0,
        },
    );
    app.window_event(
        "centre",
        &WindowEvent::Touch {
            window,
            phase: tinshell_app::TouchPhase::Up,
            id: 2,
            x,
            y: y - 120.0,
        },
    );
    assert!(app.centre.scroll.offset > before);
    assert!(app.centre_visible);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn centre_pointer_events_use_the_v1_scene_hit_map() {
    let (env, dir) = test_env("centre-pointer");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let mut first = NotificationInput::new("chat", "one", "body");
    first.actions.push(NotificationAction {
        id: "open".into(),
        label: "Open".into(),
    });
    app.accept_notification(first, 1_000);
    app.accept_notification(NotificationInput::new("chat", "two", "body"), 2_000);
    app.show_centre();
    let bindings = app.window_bindings();
    let centre = bindings.iter().find(|b| b.key == "centre").unwrap();
    let tinshell_window::WindowKind::Layer(layer) = &centre.spec.kind else {
        panic!("expected layer window");
    };
    assert_eq!(
        (layer.width, layer.height),
        (
            tinshell_window::SurfaceDimension::Px(500),
            tinshell_window::SurfaceDimension::Px(app.centre.panel.height as u32)
        )
    );
    let window = tinshell_app::WindowId(1);
    let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
        window,
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    let (dnd_x, dnd_y) = app.centre.scene_point(434.0, 34.0);
    app.window_event("centre", &pointer(PointerKind::Motion, dnd_x, dnd_y));
    assert_eq!(
        app.centre.hovered_hit,
        Some(crate::centre::CentreHit::DndToggle)
    );
    app.window_event("centre", &pointer(PointerKind::Press(0x110), dnd_x, dnd_y));
    assert!(app.dnd());
    let (hx, hy) = app.centre.scene_point(100.0, 80.0);
    app.window_event("centre", &pointer(PointerKind::Press(0x110), hx, hy));
    assert!(app.centre.expanded_key.is_none());
    app.window_event("centre", &pointer(PointerKind::Press(0x110), hx, hy));
    assert_eq!(app.centre.expanded_key.as_deref(), Some("chat"));
    let (action_x, action_y) = app.centre.scene_point(80.0, 200.0);
    app.window_event("centre", &pointer(PointerKind::Motion, action_x, action_y));
    assert!(matches!(
        app.centre.hovered_hit,
        Some(crate::centre::CentreHit::Action { index: 0, .. })
            | Some(crate::centre::CentreHit::Card { .. })
    ));
    let before = app.store.history().len();
    let (close_x, close_y) = app.centre.scene_point(467.0, 118.0);
    app.window_event(
        "centre",
        &pointer(PointerKind::Press(0x110), close_x, close_y),
    );
    assert_eq!(app.store.history().len(), before - 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn private_bus_answers_capabilities_notify_and_close_signal_through_poll_daemon() {
    use crate::daemon::{CAPABILITIES, NOTIFICATIONS_INTERFACE, NOTIFICATIONS_PATH};
    use std::time::{Duration, Instant};
    use tinshell_services::dbus::{
        DbusValue, HEADER_MEMBER, HEADER_REPLY_SERIAL, Message, NameOwner, SessionBus,
        TYPE_METHOD_RETURN, TYPE_SIGNAL,
    };

    fn read_reply(client: &mut SessionBus, serial: u32) -> Message {
        loop {
            let message = client
                .read_message()
                .unwrap()
                .expect("reply before read timeout");
            if message.header_u32(HEADER_REPLY_SERIAL) == Some(serial) {
                return message;
            }
        }
    }

    fn notify_values() -> Vec<DbusValue> {
        vec![
            DbusValue::String("fixture-app".into()),
            DbusValue::UInt32(0),
            DbusValue::String(String::new()),
            DbusValue::String("E2E summary".into()),
            DbusValue::String("E2E body".into()),
            DbusValue::Array(Vec::new()),
            DbusValue::Dict(Vec::new()),
            DbusValue::Int32(-1),
        ]
    }

    let bus = PrivateBus::start("e2e");
    let (env, dir) = test_env("dbus-e2e");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let bus_name = app.daemon_bus_name().to_string();
    assert!(bus_name.starts_with("org.tinshell.v2dev."));
    let mut server = SessionBus::connect_address(&bus.address).unwrap();
    assert!(matches!(
        server.request_name(&bus_name).unwrap(),
        NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
    ));
    app.daemon_bus = Some(server);

    let (phase_one_tx, phase_one_rx) = std::sync::mpsc::channel();
    let (continue_tx, continue_rx) = std::sync::mpsc::channel::<()>();
    let address = bus.address.clone();
    let destination = bus_name.clone();
    let client = std::thread::spawn(move || {
        let mut client = SessionBus::connect_address(&address).unwrap();
        client.set_read_timeout(Duration::from_secs(5));
        let add_match = Message::method_call(
            1,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "AddMatch",
            "s",
            &[DbusValue::String(format!(
                "type='signal',interface='{NOTIFICATIONS_INTERFACE}',path='{NOTIFICATIONS_PATH}'"
            ))],
        )
        .unwrap();
        client.call(&add_match).unwrap();
        let capabilities = Message::method_call(
            2,
            &destination,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
            "GetCapabilities",
            "",
            &[],
        )
        .unwrap();
        let notify = Message::method_call(
            3,
            &destination,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
            "Notify",
            "susssasa{sv}i",
            &notify_values(),
        )
        .unwrap();
        client.write_message(&capabilities).unwrap();
        client.write_message(&notify).unwrap();
        let capabilities_reply = read_reply(&mut client, 2);
        assert_eq!(capabilities_reply.msg_type, TYPE_METHOD_RETURN);
        assert_eq!(
            capabilities_reply.body_values().unwrap(),
            vec![DbusValue::Array(
                CAPABILITIES
                    .iter()
                    .map(|capability| DbusValue::String((*capability).into()))
                    .collect()
            )]
        );
        let notify_reply = read_reply(&mut client, 3);
        assert_eq!(notify_reply.msg_type, TYPE_METHOD_RETURN);
        assert_eq!(
            notify_reply.body_values().unwrap(),
            vec![DbusValue::UInt32(1)]
        );
        phase_one_tx.send(()).unwrap();
        continue_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let close = Message::method_call(
            4,
            &destination,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
            "CloseNotification",
            "u",
            &[DbusValue::UInt32(1)],
        )
        .unwrap();
        client.write_message(&close).unwrap();
        let close_reply = read_reply(&mut client, 4);
        assert_eq!(close_reply.msg_type, TYPE_METHOD_RETURN);
        assert!(close_reply.body_values().unwrap().is_empty());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let message = client
                .read_message()
                .unwrap()
                .expect("NotificationClosed signal before read timeout");
            if message.msg_type == TYPE_SIGNAL
                && message.header_string(HEADER_MEMBER) == Some("NotificationClosed")
            {
                assert_eq!(
                    message.body_values().unwrap(),
                    vec![DbusValue::UInt32(1), DbusValue::UInt32(3)]
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "NotificationClosed signal did not arrive"
            );
        }
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut handled = false;
    let mut phase_one_done = false;
    while Instant::now() < deadline && !phase_one_done {
        if app.poll_daemon(0).unwrap() {
            handled = true;
        }
        match phase_one_rx.try_recv() {
            Ok(()) => phase_one_done = true,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
        }
    }
    if !phase_one_done {
        let _ = continue_tx.send(());
        let _ = client.join();
        panic!("notification daemon did not answer GetCapabilities and Notify");
    }
    assert!(handled);
    let entry = app.store.live_entry(1).expect("live notification");
    assert_eq!(entry.summary, "E2E summary");
    assert_eq!(app.store.popup_ids(), &[1]);
    assert_eq!(app.persistence.load().len(), 1);

    continue_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !client.is_finished() {
        let _ = app.poll_daemon(0).unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        client.is_finished(),
        "CloseNotification exchange did not finish"
    );
    client.join().unwrap();
    assert!(app.store.live_entry(1).is_none());
    assert!(app.store.popup_ids().is_empty());
    assert_eq!(app.store.history().len(), 1);
    drop(bus);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn idle_service_has_no_poll_deadline_and_bus_call_wakes_it() {
    use crate::daemon::CAPABILITIES;
    use std::time::{Duration, Instant};
    use tinshell_services::dbus::{DbusValue, HEADER_REPLY_SERIAL, Message, NameOwner, SessionBus};

    let bus = PrivateBus::start("wake");
    let (env, dir) = test_env("idle-wake");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let bus_name = app.daemon_bus_name().to_string();
    let mut server = SessionBus::connect_address(&bus.address).unwrap();
    assert!(matches!(
        server.request_name(&bus_name).unwrap(),
        NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
    ));
    app.daemon_bus = Some(server);
    let registry = app.register_commands();
    let mut service = Service::new(app, registry).unwrap();
    NotificationsApp::attach_service_hooks(&mut service);
    let control = service.runtime.control();
    service.state.attach_wake(control);
    let _ = service.poll(Some(Duration::ZERO)).unwrap();
    assert!(
        service.next_deadline_ms().is_none(),
        "idle notifications service kept a poll deadline"
    );

    let address = bus.address.clone();
    let destination = bus_name.clone();
    let client = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        let mut client = SessionBus::connect_address(&address).unwrap();
        client.set_read_timeout(Duration::from_secs(2));
        let serial = client.allocate_serial();
        let message = Message::method_call(
            serial,
            &destination,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "GetCapabilities",
            "",
            &[],
        )
        .unwrap();
        client.write_message(&message).unwrap();
        loop {
            let Some(reply) = client.read_message().unwrap() else {
                panic!("capabilities reply timed out");
            };
            if reply.header_u32(HEADER_REPLY_SERIAL) == Some(serial) {
                return reply.body_values().unwrap();
            }
        }
    });

    let started = Instant::now();
    let _ = service.poll(Some(Duration::from_secs(2))).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "bus call did not wake the idle service: {:?}",
        started.elapsed()
    );
    let _ = service.poll(Some(Duration::ZERO)).unwrap();
    let body = client.join().unwrap();
    assert_eq!(
        body,
        vec![DbusValue::Array(
            CAPABILITIES
                .iter()
                .map(|capability| DbusValue::String((*capability).into()))
                .collect()
        )]
    );
    assert!(service.next_deadline_ms().is_none());
    drop(bus);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn private_bus_answers_gdbus_get_capabilities_notify_and_error_calls() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use tinshell_services::dbus::{NameOwner, SessionBus};

    fn run_gdbus(
        app: &mut NotificationsApp,
        address: &str,
        destination: &str,
        method: &str,
        arguments: &[&str],
    ) -> std::process::Output {
        let mut command = Command::new("gdbus");
        command.args([
            "call",
            "--address",
            address,
            "--dest",
            destination,
            "--object-path",
            "/org/freedesktop/Notifications",
            "--method",
            method,
        ]);
        command.args(arguments);
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("gdbus starts");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = app.poll_daemon(0).unwrap();
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("gdbus hung calling {method}");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        child.wait_with_output().expect("gdbus output")
    }

    if Command::new("gdbus").arg("--version").output().is_err() {
        return;
    }
    let bus = PrivateBus::start("gdbus");
    let (env, dir) = test_env("gdbus-e2e");
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let bus_name = app.daemon_bus_name().to_string();
    assert!(bus_name.starts_with("org.tinshell.v2dev."));
    let mut server = SessionBus::connect_address(&bus.address).unwrap();
    assert!(matches!(
        server.request_name(&bus_name).unwrap(),
        NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
    ));
    app.daemon_bus = Some(server);

    let capabilities = run_gdbus(
        &mut app,
        &bus.address,
        &bus_name,
        "org.freedesktop.Notifications.GetCapabilities",
        &[],
    );
    assert!(
        capabilities.status.success(),
        "GetCapabilities stderr: {}",
        String::from_utf8_lossy(&capabilities.stderr)
    );
    let text = String::from_utf8_lossy(&capabilities.stdout);
    assert!(text.contains("action-icons"), "capabilities: {text}");
    assert!(text.contains("sound"), "capabilities: {text}");

    let notify = run_gdbus(
        &mut app,
        &bus.address,
        &bus_name,
        "org.freedesktop.Notifications.Notify",
        &[
            "'fixture-app'",
            "uint32 0",
            "''",
            "'GDBus summary'",
            "'GDBus body'",
            "@as []",
            "@a{sv} {}",
            "int32 -1",
        ],
    );
    assert!(
        notify.status.success(),
        "Notify stderr: {}",
        String::from_utf8_lossy(&notify.stderr)
    );
    assert!(
        String::from_utf8_lossy(&notify.stdout).contains("uint32 1"),
        "Notify output: {}",
        String::from_utf8_lossy(&notify.stdout)
    );
    let entry = app.store.live_entry(1).expect("live notification");
    assert_eq!(entry.summary, "GDBus summary");
    assert_eq!(app.store.popup_ids(), &[1]);
    assert_eq!(app.persistence.load().len(), 1);

    let error = run_gdbus(
        &mut app,
        &bus.address,
        &bus_name,
        "org.freedesktop.Notifications.NoSuchMethod",
        &[],
    );
    assert!(!error.status.success());
    assert!(
        String::from_utf8_lossy(&error.stderr).contains("UnknownMethod"),
        "error stderr: {}",
        String::from_utf8_lossy(&error.stderr)
    );
    drop(bus);
    let _ = std::fs::remove_dir_all(dir);
}
