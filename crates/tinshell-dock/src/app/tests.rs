use super::*;
use crate::clock::DialTime;
use crate::state::OverflowMode;
use tinshell_app::AppIdentity;
use tinshell_ipc::{Call, Reply, Request};
use tinshell_paths::{MapEnv, Paths};

fn test_env(name: &str) -> AppEnv {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-dock-app-test-{}-{name}",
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
    let mut app = DockApp::mount_with_backend(test_env(name), &[], Backend::empty()).unwrap();
    install_fake(&mut app);
    app
}

fn install_fake(app: &mut DockApp) -> crate::runner::tests::FakeRunner {
    let fake = crate::runner::tests::FakeRunner::new();
    let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
        std::sync::Arc::new(fake.clone());
    app.external = external.clone();
    app.models.external = Some(external);
    fake
}

struct FakePowerProvider {
    log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl tinshell_applets::domains::power::PowerProvider for FakePowerProvider {
    fn acquire_inhibit(&mut self) -> Result<u32, String> {
        self.log.lock().unwrap().push("acquire".to_string());
        Ok(42)
    }

    fn release_inhibit(&mut self, handle: u32) {
        self.log.lock().unwrap().push(format!("release={handle}"));
    }

    fn run_session_command(
        &mut self,
        action: tinshell_applets::domains::power::PowerAction,
    ) -> Result<(), String> {
        self.log.lock().unwrap().push(format!("session={action:?}"));
        Ok(())
    }

    fn spawn_action(&mut self, action: tinshell_applets::domains::power::PowerAction) {
        self.log.lock().unwrap().push(format!("spawn={action:?}"));
    }
}

fn power_mount(
    env: AppEnv,
    state_path: &Path,
    log: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> DockApp {
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(
        tinshell_applets::domains::power::PowerDomain::with_provider(
            Box::new(FakePowerProvider { log: log.clone() }),
            state_path.to_path_buf(),
        ),
    ));
    let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
    let fake = std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
    app.external = fake.clone();
    app.models.external = Some(fake);
    app
}

#[test]
fn mount_restores_sleep_inhibit_and_toggles_persist_both_directions() {
    use tinshell_applets::domains::power::STORE_KEY;

    let env = test_env("lock-restore");
    let state_path = env.paths.state_file("power", "state.json");
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut app = power_mount(env.clone(), &state_path, &log);
    let blocked = app
        .typed_config
        .appearance
        .icons
        .lock_session_locked_allowed
        .clone();
    let allowed = app
        .typed_config
        .appearance
        .icons
        .lock_session_unlocked_allowed
        .clone();
    assert!(!app.models.lock_session.inhibit);
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[0],
        allowed
    );
    assert!(log.lock().unwrap().is_empty());

    let external = app.external.clone();
    crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
        backend: &mut app.backend,
        models: &mut app.models,
        config: &app.typed_config,
        key: "lockSession",
        step: 0,
        now_ms: 100,
        external: &external,
        home: &app.env.paths.home,
    });
    app.refresh_live_samples();
    assert!(app.models.lock_session.inhibit);
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[0],
        blocked
    );
    let sample = app.samples.get("lockSession").unwrap();
    match sample.visual.as_ref().expect("lockSession sample") {
        crate::render::LiveVisual::Step(step) => {
            assert_eq!(step.steps[0], blocked);
            assert_eq!(
                step.icon,
                crate::live::StepIcon::LockSession {
                    inhibit: true,
                    dnd_enabled: false,
                }
            );
        }
        other => panic!("unexpected sample {other:?}"),
    }
    assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored[STORE_KEY], Value::Bool(true));

    app.refresh_all_models(200);
    app.tick(300);
    app.refresh_live_samples();
    assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
    drop(app);

    let restored_log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut restored = power_mount(env.clone(), &state_path, &restored_log);
    assert!(restored.models.lock_session.inhibit);
    assert_eq!(
        restored
            .models
            .step_emojis("lockSession", &restored.typed_config)[0],
        blocked
    );
    assert_eq!(restored_log.lock().unwrap().as_slice(), &["acquire"]);

    let external = restored.external.clone();
    crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
        backend: &mut restored.backend,
        models: &mut restored.models,
        config: &restored.typed_config,
        key: "lockSession",
        step: 0,
        now_ms: 400,
        external: &external,
        home: &restored.env.paths.home,
    });
    restored.refresh_live_samples();
    assert!(!restored.models.lock_session.inhibit);
    assert_eq!(
        restored
            .models
            .step_emojis("lockSession", &restored.typed_config)[0],
        allowed
    );
    assert_eq!(
        restored_log.lock().unwrap().as_slice(),
        &["acquire", "release=42"]
    );
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(stored[STORE_KEY], Value::Bool(false));
    drop(restored);

    let off_log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let off = power_mount(env, &state_path, &off_log);
    assert!(!off.models.lock_session.inhibit);
    assert_eq!(
        off.models.step_emojis("lockSession", &off.typed_config)[0],
        allowed
    );
    assert!(off_log.lock().unwrap().is_empty());
}

#[test]
fn lock_session_inhibit_pending_holds_intent_and_confirms_or_rolls_back() {
    let env = test_env("lock-pending");
    let state_path = env.paths.state_file("power", "state.json");
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut app = power_mount(env, &state_path, &log);
    let blocked = app
        .typed_config
        .appearance
        .icons
        .lock_session_locked_allowed
        .clone();
    let allowed = app
        .typed_config
        .appearance
        .icons
        .lock_session_unlocked_allowed
        .clone();
    let external = app.external.clone();
    let select_sleep = |app: &mut DockApp, now_ms: u64| {
        crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
            backend: &mut app.backend,
            models: &mut app.models,
            config: &app.typed_config,
            key: "lockSession",
            step: 0,
            now_ms,
            external: &external,
            home: &app.env.paths.home,
        });
        app.refresh_live_samples();
    };

    select_sleep(&mut app, 100);
    assert!(app.models.lock_session.inhibit);
    assert_eq!(app.models.lock_session.pending_inhibit(), Some(true));
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[0],
        blocked
    );
    assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);

    app.apply_backend_update(
        &BackendUpdate {
            domain: "power".to_string(),
            member: "isInhibitActive".to_string(),
            value: Value::Bool(false),
        },
        200,
    );
    assert!(app.models.lock_session.inhibit, "stale poll ignored");
    assert_eq!(app.models.lock_session.pending_inhibit(), Some(true));

    app.apply_backend_update(
        &BackendUpdate {
            domain: "power".to_string(),
            member: "isInhibitActive".to_string(),
            value: Value::Bool(true),
        },
        300,
    );
    assert!(app.models.lock_session.inhibit);
    assert_eq!(app.models.lock_session.pending_inhibit(), None);

    select_sleep(&mut app, 400);
    assert!(!app.models.lock_session.inhibit);
    assert_eq!(app.models.lock_session.pending_inhibit(), Some(false));
    assert_eq!(
        app.models.step_emojis("lockSession", &app.typed_config)[0],
        allowed
    );
    select_sleep(&mut app, 500);
    assert!(app.models.lock_session.inhibit);
    assert_eq!(app.models.lock_session.pending_inhibit(), Some(true));
    assert_eq!(
        log.lock().unwrap().as_slice(),
        &["acquire", "release=42", "acquire"]
    );
    app.apply_backend_update(
        &BackendUpdate {
            domain: "power".to_string(),
            member: "isInhibitActive".to_string(),
            value: Value::Bool(true),
        },
        600,
    );
    assert_eq!(app.models.lock_session.pending_inhibit(), None);

    app.models.lock_session.pending_inhibit = Some(true);
    app.models.lock_session.pending_inhibit_previous = Some(false);
    app.models.lock_session.inhibit = true;
    app.apply_backend_update(
        &BackendUpdate {
            domain: "power".to_string(),
            member: "powerActionResult".to_string(),
            value: serde_json::json!({
                "ok": false,
                "action": "inhibit",
                "inhibit": true,
                "error": "Inhibit DBus call failed",
            }),
        },
        700,
    );
    assert!(!app.models.lock_session.inhibit, "failure rolls back");
    assert_eq!(app.models.lock_session.pending_inhibit(), None);
}

#[test]
fn wifi_toggle_keeps_pending_state_and_ignores_stale_status() {
    let mut script = ScriptBackend::new();
    script.set(
        "wifiStatus",
        serde_json::json!({"enabled": false, "connected": false, "signal": 0, "connectivity": "none"}),
    );
    script.set("setWifiEnabled", Value::Null);
    script.set("netState", serde_json::json!({"downRing": 0, "upRing": 0}));
    script.set(
        "wifiSnapshot",
        serde_json::json!({
            "status": {"enabled": false, "connected": false, "signal": 0, "connectivity": "none"},
            "networks": [],
            "saved": [],
            "scanning": false,
            "pendingAction": null
        }),
    );
    script.set("scanWifiNetworks", serde_json::json!([]));
    script.set("savedSsidList", serde_json::json!([]));
    let mut app = app("wifi-toggle-bounce");
    app.backend = script.backend(&[
        (
            "wifi",
            &[
                "wifiStatus",
                "setWifiEnabled",
                "wifiSnapshot",
                "scanWifiNetworks",
                "savedSsidList",
            ],
        ),
        ("network", &["netState"]),
    ]);
    hold_all_poll_deadlines(&mut app, 30_000);
    app.models.wifi.enabled = false;
    app.models.wifi.hidden = true;
    app.models.wifi.pending_toggle = None;
    app.models.wifi.pending_toggle_previous = None;

    // Off -> on: the immediate stale poll must not snap the applet back.
    app.run_step_action("wifi", 1, 100);
    assert_eq!(app.models.wifi.pending_toggle, Some(true));
    assert!(app.models.wifi.enabled);
    assert!(!app.models.wifi.hidden);
    assert_eq!(app.models.wifi.step.target, 1.0);

    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": false, "connected": false, "signal": 0, "connectivity": "none"}),
    );
    app.tick(200);
    assert_eq!(app.models.wifi.pending_toggle, Some(true));
    assert!(app.models.wifi.enabled);
    assert_eq!(app.models.wifi.step.target, 1.0);
    let config = app.typed_config.clone();
    app.models
        .refresh_group(&mut app.backend, &config, "wifi", 250, None, None);
    assert!(app.models.wifi.enabled);
    assert_eq!(app.models.wifi.pending_toggle, Some(true));

    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": true, "connected": false, "signal": 40, "connectivity": "full"}),
    );
    app.tick(300);
    assert!(app.models.wifi.enabled);
    assert_eq!(app.models.wifi.pending_toggle, None);
    assert_eq!(app.models.wifi.pending_toggle_previous, None);

    // On -> off: stale true values must not snap the applet back either.
    script.set(
        "wifiStatus",
        serde_json::json!({"enabled": true, "connected": false, "signal": 40, "connectivity": "full"}),
    );
    app.run_step_action("wifi", 0, 500);
    assert_eq!(app.models.wifi.pending_toggle, Some(false));
    assert!(!app.models.wifi.enabled);
    assert!(app.models.wifi.hidden);
    assert_eq!(app.models.wifi.step.target, 0.0);
    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": true, "connected": false, "signal": 40, "connectivity": "full"}),
    );
    app.tick(550);
    assert_eq!(app.models.wifi.pending_toggle, Some(false));
    assert!(!app.models.wifi.enabled);
    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": false, "connected": false, "signal": 0, "connectivity": "none"}),
    );
    app.tick(600);
    assert!(!app.models.wifi.enabled);
    assert_eq!(app.models.wifi.pending_toggle, None);

    // Rapid repeat clicks keep the latest desired state and ignore the
    // earlier status event.
    let before_repeat = script.calls_for("setWifiEnabled");
    app.run_step_action("wifi", 1, 700);
    assert_eq!(app.models.wifi.pending_toggle, Some(true));
    assert!(app.models.wifi.enabled);
    app.run_step_action("wifi", 0, 710);
    assert_eq!(app.models.wifi.pending_toggle, Some(false));
    assert!(!app.models.wifi.enabled);
    assert!(script.calls_for("setWifiEnabled") >= before_repeat + 2);
    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": true, "connected": false, "signal": 40, "connectivity": "full"}),
    );
    app.tick(750);
    assert_eq!(app.models.wifi.pending_toggle, Some(false));
    assert!(!app.models.wifi.enabled);
    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": false, "connected": false, "signal": 0, "connectivity": "none"}),
    );
    app.tick(800);
    assert_eq!(app.models.wifi.pending_toggle, None);
    assert!(!app.models.wifi.enabled);
}

struct FakeWifiDomain {
    connected: std::sync::Arc<std::sync::Mutex<bool>>,
    events: std::sync::Arc<std::sync::Mutex<Vec<tinshell_applets::domains::DomainEvent>>>,
    status_calls: std::sync::Arc<std::sync::Mutex<usize>>,
}

impl tinshell_applets::domains::Domain for FakeWifiDomain {
    fn name(&self) -> &'static str {
        "wifi"
    }

    fn members(&self) -> &'static [&'static str] {
        &["wifiStatus", "subscribeWifiStatus"]
    }

    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "wifiStatus" => {
                *self.status_calls.lock().unwrap() += 1;
                Ok(serde_json::json!({
                    "enabled": true,
                    "connected": *self.connected.lock().unwrap(),
                    "signal": 80,
                    "connectivity": "full"
                }))
            }
            _ => Ok(Value::Null),
        }
    }

    fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

#[test]
fn wifi_watch_event_refreshes_the_live_model_without_waiting_for_the_poll() {
    let env = test_env("wifi-event");
    let connected = std::sync::Arc::new(std::sync::Mutex::new(false));
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let status_calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(FakeWifiDomain {
        connected: connected.clone(),
        events: events.clone(),
        status_calls: status_calls.clone(),
    }));
    let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
    install_fake(&mut app);
    assert!(!app.models.wifi.connected);
    assert_ne!(app.models.wifi.glyph_name(), "wifiConnectedGood");

    *connected.lock().unwrap() = true;
    events
        .lock()
        .unwrap()
        .push(tinshell_applets::domains::DomainEvent::new(
            "subscribeWifiStatus",
            serde_json::json!({"event": [true]}),
        ));
    assert!(app.poll_backend(1_000));
    assert!(app.models.wifi.connected);
    assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
    let sample = app.samples.get("wifi").unwrap();
    match sample.visual.as_ref().expect("wifi sample") {
        crate::render::LiveVisual::Step(step) => {
            assert_eq!(step.key, "wifi");
            assert!(step.steps.len() >= 2);
        }
        other => panic!("unexpected sample {other:?}"),
    }
}

#[test]
fn wifi_pushed_status_update_applies_without_another_backend_call() {
    let env = test_env("wifi-pushed");
    let connected = std::sync::Arc::new(std::sync::Mutex::new(false));
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let status_calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(FakeWifiDomain {
        connected: connected.clone(),
        events: events.clone(),
        status_calls: status_calls.clone(),
    }));
    let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
    install_fake(&mut app);
    assert!(!app.models.wifi.connected);
    let before = *status_calls.lock().unwrap();
    events
        .lock()
        .unwrap()
        .push(tinshell_applets::domains::DomainEvent::new(
            "wifiStatus",
            serde_json::json!({
                "enabled": true,
                "connected": true,
                "signal": 80,
                "connectivity": "full"
            }),
        ));
    assert!(app.poll_backend(1_000));
    assert_eq!(*status_calls.lock().unwrap(), before);
    assert!(app.models.wifi.connected);
    assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
}

struct FakeCpuDomain {
    temperature: std::sync::Arc<std::sync::Mutex<f64>>,
}

impl tinshell_applets::domains::Domain for FakeCpuDomain {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn members(&self) -> &'static [&'static str] {
        &["cpuUtilization", "ramUtilization", "cpuTemperature"]
    }

    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "cpuTemperature" => Ok(Value::from(*self.temperature.lock().unwrap())),
            _ => Ok(Value::from(25.0)),
        }
    }
}

#[test]
fn performance_temperature_readout_walks_on_frame_deadlines_without_snapping() {
    let env = test_env("temp-tick");
    let temperature = std::sync::Arc::new(std::sync::Mutex::new(40.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(FakeCpuDomain {
        temperature: temperature.clone(),
    }));
    let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
    install_fake(&mut app);
    assert_eq!(app.models.performance.temp_tick.value(), 40.0);
    *temperature.lock().unwrap() = 70.0;
    app.models.refresh_group(
        &mut app.backend,
        &app.typed_config,
        "performance",
        1_000,
        None,
        None,
    );
    assert_eq!(app.models.performance.temp, Some(70.0));
    assert_eq!(app.models.performance.temp_tick.value(), 40.0);
    let first_deadline = app
        .models
        .performance
        .temp_tick
        .next_deadline_ms()
        .expect("temperature deadline");
    assert!((first_deadline - 1_000.0 - 1000.0 / 60.0).abs() < 1e-3);
    let mut frames = 0;
    let mut intermediate = false;
    while let Some(deadline) = app.models.performance.temp_tick.next_deadline_ms() {
        app.tick(deadline.ceil() as u64);
        let value = app.models.performance.temp_tick.value();
        if value > 40.0 && value < 70.0 {
            intermediate = true;
        }
        frames += 1;
        assert!(frames < 500, "temperature walk did not settle");
    }
    assert!(intermediate);
    assert_eq!(app.models.performance.temp_tick.value(), 70.0);
}

struct FakeBatteryDomain {
    wattage: std::sync::Arc<std::sync::Mutex<Option<f64>>>,
}

impl tinshell_applets::domains::Domain for FakeBatteryDomain {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn members(&self) -> &'static [&'static str] {
        &["batteryState"]
    }

    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "batteryState" => {
                let wattage = *self.wattage.lock().unwrap();
                Ok(serde_json::json!({
                    "percentage": 80.0,
                    "wattage": wattage,
                    "status": "Discharging"
                }))
            }
            _ => Ok(Value::Null),
        }
    }
}

#[test]
fn battery_wattage_readout_walks_on_frame_deadlines_without_snapping() {
    let env = test_env("watt-tick");
    let wattage = std::sync::Arc::new(std::sync::Mutex::new(Some(-10.0)));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(FakeBatteryDomain {
        wattage: wattage.clone(),
    }));
    let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
    install_fake(&mut app);
    app.apply_overflow_mode(OverflowMode::Show);
    app.sync_model_visibility();
    app.models.battery.visible = true;
    assert_eq!(app.models.battery.wattage_tick.value(), 10.0);
    *wattage.lock().unwrap() = Some(-16.0);
    app.models.refresh_group(
        &mut app.backend,
        &app.typed_config,
        "battery",
        1_000,
        None,
        None,
    );
    assert_eq!(app.models.battery.wattage, Some(-16.0));
    assert_eq!(app.models.battery.wattage_tick.value(), 10.0);
    assert!(app.models.battery.wattage_tick.next_deadline_ms().is_some());
    let mut frames = 0;
    let mut intermediate = false;
    while let Some(deadline) = app.models.battery.wattage_tick.next_deadline_ms() {
        app.tick(deadline.ceil() as u64);
        let value = app.models.battery.wattage_tick.value();
        if value > 10.0 && value < 16.0 {
            intermediate = true;
        }
        frames += 1;
        assert!(frames < 500, "wattage walk did not settle");
    }
    assert!(intermediate);
    assert_eq!(app.models.battery.wattage_tick.value(), 16.0);
}

#[test]
fn mount_migrates_legacy_position_and_mounts_applets() {
    let mut app = app("mount");
    assert_eq!(app.mounted_applets.len(), 12);
    assert_eq!(app.row.applets().len(), 12);
    assert_eq!(app.state.position(), crate::state::DEFAULT_POSITION);
    app.stamp_clock(DialTime::fixed(12, 0, 0));
    assert_eq!(app.clock.time.hh, "12");
    app.apply_overflow_mode(OverflowMode::Show);
    assert_eq!(app.row.mode(), OverflowMode::Show);
    assert_eq!(app.state.overflow_mode(), "show");
}

#[test]
fn layer_specs_describe_pill_menu_and_corner_windows() {
    let app = app("specs");
    let specs = app.layer_specs();
    assert_eq!(specs.len(), 3);
    assert_eq!(specs[0].namespace, "tinshell-v2-dev-dock-dock-pill");
    assert_eq!(specs[1].namespace, "tinshell-v2-dev-dock-dock-menu");
    assert_eq!(specs[2].namespace, "tinshell-v2-dev-dock-dock-corner");
    let icon_size = app.typed_config.layout.icon_size;
    let (alloc_start, alloc_end) = app.row.allocation_band(icon_size).unwrap();
    let expected_len = (alloc_end - alloc_start).round() as u32;
    assert_eq!(specs[0].wire_size(), (expected_len, 140));
    assert_eq!(specs[0].margins.right, 0);
    assert_eq!(specs[0].margins.left, alloc_start.round() as i32);
    assert_eq!(
        f64::from(expected_len) + alloc_start.round(),
        app.screen_size.0 - 8.0
    );
}

#[test]
fn dock_pill_layer_geometry_matches_rendered_buffer_for_all_positions_and_modes() {
    use crate::layout::{Axis, POSITIONS, row_end_anchored};
    use tinshell_app::WindowApplication;

    let mut app = app("geometry-matrix");
    app.set_screen_size(1440.0, 900.0);
    let icon = app.typed_config.layout.icon_size;
    for position in POSITIONS {
        app.commit_position(position);
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            app.apply_overflow_mode(mode);
            app.sync_model_visibility();
            let specs = app.layer_specs();
            let pill = &specs[0];
            let geometry = app.row.geometry();
            let (screen_row, margin_end) = match geometry.row_axis {
                Axis::X => (app.screen_size.0, geometry.margin.right),
                Axis::Y => (app.screen_size.1, geometry.margin.bottom),
            };
            let row_len = app.router.band_len.max(icon).round() as u32;
            let (width, height) = match geometry.grow_axis {
                Axis::Y => (row_len, 140),
                Axis::X => (140, row_len),
            };
            assert_eq!(pill.wire_size(), (width, height), "{position} {mode:?}");
            let margin_start = match geometry.row_axis {
                Axis::X => pill.margins.left,
                Axis::Y => pill.margins.top,
            };
            assert_eq!(
                f64::from(margin_start),
                app.router.band_start.round(),
                "{position} {mode:?} row start"
            );
            assert!(app.router.band_start >= 0.0);
            assert!(app.router.band_start + f64::from(row_len) <= screen_row);
            if row_end_anchored(geometry) {
                assert_eq!(
                    app.router.band_start + f64::from(row_len),
                    screen_row - margin_end,
                    "{position} {mode:?} right edge"
                );
            }
            let rendered = app.render_window("pill", width, height, 1.0).unwrap();
            assert_eq!(
                (rendered.width() as u32, rendered.height() as u32),
                (width, height),
                "{position} {mode:?} buffer"
            );
            for entry in app.row.entries().iter().filter(|entry| !entry.hidden) {
                let local = entry.slot - app.router.band_start;
                assert!(
                    local >= -0.5,
                    "{position} {mode:?} {} clipped start",
                    entry.name
                );
                assert!(
                    local + icon <= f64::from(row_len) + 0.5,
                    "{position} {mode:?} {} clipped end",
                    entry.name
                );
            }
        }
    }
}

#[test]
fn overflow_visibility_transitions_keep_preallocated_pill_band() {
    let mut app = app("band-transitions");
    app.set_screen_size(1440.0, 900.0);
    app.commit_position("top-right");
    let icon = app.typed_config.layout.icon_size;
    let (alloc_start, alloc_end) = app.row.allocation_band(icon).unwrap();
    let expected_len = (alloc_end - alloc_start).round() as u32;
    let auto = app.layer_specs()[0].wire_size();
    assert_eq!(auto.0, expected_len);
    app.apply_overflow_mode(OverflowMode::Show);
    let show = app.layer_specs()[0].wire_size();
    assert_eq!(show, auto);
    assert_eq!(app.router.band_start + f64::from(show.0), 1432.0);
    app.apply_overflow_mode(OverflowMode::Hide);
    let hide = app.layer_specs()[0].wire_size();
    assert_eq!(hide, auto);
    assert_eq!(app.router.band_start + f64::from(hide.0), 1432.0);
    app.apply_overflow_mode(OverflowMode::Auto);
    assert_eq!(app.layer_specs()[0].wire_size(), auto);
    assert_eq!(app.router.band_start + f64::from(auto.0), 1432.0);
}

#[test]
fn fade_in_and_out_track_opacity() {
    let mut app = app("fade");
    assert_eq!(app.opacity(0.0), 0.0);
    assert!(app.opacity(100.0) > 0.8);
    assert_eq!(app.opacity(200.0), 1.0);
    app.fade_out(1000.0);
    assert_eq!(app.opacity(1000.0), 1.0);
    assert_eq!(app.opacity(1200.0), 0.0);
    app.fade_in(2000.0);
    assert_eq!(app.opacity(2200.0), 1.0);
}

#[test]
fn service_handles_namespaces_invoke_and_quit() {
    let mut service = app("service").service().unwrap();
    let namespaces = service.handle_request(&Request::new(1, Call::ListNamespaces));
    match namespaces.0.reply {
        Reply::Json { value } => {
            let names = value["namespaces"].as_array().unwrap();
            assert!(names.iter().any(|name| name == "dock"));
            assert!(names.iter().any(|name| name == "applets"));
        }
        other => panic!("expected namespace list, got {other:?}"),
    }
    let ping = service.handle_request(&Request::new(
        2,
        Call::Invoke {
            argv: vec!["dock".into(), "ping".into()],
        },
    ));
    assert_eq!(ping.0.reply, Reply::text("pong"));
    let quit = service.handle_request(&Request::new(3, Call::Quit));
    assert!(quit.1);
    assert_eq!(quit.0.reply, Reply::text("ok"));
}

#[test]
fn screengrab_command_copies_still_through_wl_copy_stub_only_on_request() {
    struct CopyDomain {
        name: &'static str,
        file: String,
        still_ok: bool,
    }
    impl tinshell_applets::domains::Domain for CopyDomain {
        fn name(&self) -> &'static str {
            self.name
        }
        fn members(&self) -> &'static [&'static str] {
            if self.name == "screengrab" {
                &[
                    "resolveGeometry",
                    "takeStill",
                    "startRecording",
                    "stopRecording",
                ]
            } else {
                &["renderCapturePath"]
            }
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match (self.name, member) {
                ("screengrab", "resolveGeometry") => {
                    let mode = args.first().and_then(serde_json::Value::as_str);
                    Ok(if matches!(mode, Some("fullscreen" | "window")) {
                        serde_json::json!("0,0 10x10")
                    } else {
                        serde_json::Value::Null
                    })
                }
                ("screengrab", "takeStill") => Ok(serde_json::json!(self.still_ok)),
                ("screengrab", "startRecording") | ("screengrab", "stopRecording") => {
                    Ok(serde_json::Value::Null)
                }
                ("screengrab-naming", "renderCapturePath") => Ok(serde_json::json!(self.file)),
                _ => Ok(serde_json::Value::Null),
            }
        }
    }

    let dir = std::env::temp_dir().join(format!("tinshell-dock-copy-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let output = dir.join("capture.png");
    let image = b"\x89PNG fixture bytes".to_vec();
    std::fs::write(&output, &image).unwrap();

    let mut app = app("copy");
    let fake = install_fake(&mut app);
    app.wl_copy_command = std::path::PathBuf::from("wl-copy-stub");
    app.notify_command = std::path::PathBuf::from("notify-send");
    let mut backend = Backend::empty();
    for name in ["screengrab", "screengrab-naming"] {
        backend.register_domain(Box::new(CopyDomain {
            name,
            file: output.display().to_string(),
            still_ok: true,
        }));
    }
    app.backend = backend;

    assert!(matches!(
        app.run_capture("fullscreen", false, 0.0, true),
        CaptureOutcome::Pending { video: false, .. }
    ));
    app.tick(80);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while fake.copied.lock().unwrap().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "wl-copy call recorded"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let copy_calls = fake
        .calls()
        .into_iter()
        .filter(|call| call.program == "wl-copy-stub")
        .map(|call| call.args)
        .collect::<Vec<_>>();
    assert_eq!(copy_calls, vec![vec!["-t", "image/png"]]);
    let copied = fake.copied.lock().unwrap().clone();
    assert_eq!(copied.len(), 1);
    assert_eq!(copied[0].1, image);

    assert!(matches!(
        app.run_capture("fullscreen", false, 0.0, false),
        CaptureOutcome::Pending { video: false, .. }
    ));
    app.tick(200);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(fake.copied.lock().unwrap().len(), 1);

    assert!(matches!(
        app.run_capture("fullscreen", true, 0.0, true),
        CaptureOutcome::Pending { video: true, .. }
    ));
    app.tick(400);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(fake.copied.lock().unwrap().len(), 1);

    let mut backend = Backend::empty();
    for name in ["screengrab", "screengrab-naming"] {
        backend.register_domain(Box::new(CopyDomain {
            name,
            file: output.display().to_string(),
            still_ok: false,
        }));
    }
    app.backend = backend;
    assert!(matches!(
        app.run_capture("fullscreen", false, 0.0, true),
        CaptureOutcome::Pending { video: false, .. }
    ));
    app.tick(600);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(fake.copied.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backend_profile_event_refreshes_the_performance_model() {
    struct ProfileEventDomain {
        events: Vec<tinshell_applets::domains::DomainEvent>,
    }
    impl tinshell_applets::domains::Domain for ProfileEventDomain {
        fn name(&self) -> &'static str {
            "power-profile"
        }
        fn members(&self) -> &'static [&'static str] {
            &["readProfile", "profileStore.get"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "readProfile" => Ok(serde_json::json!("performance")),
                "profileStore.get" => {
                    let key = args.first().and_then(serde_json::Value::as_str);
                    Ok(if key == Some("autoProfile") {
                        serde_json::json!(false)
                    } else {
                        serde_json::Value::Null
                    })
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
        fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
            std::mem::take(&mut self.events)
        }
    }
    let mut app = app("profile-event");
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(ProfileEventDomain {
        events: vec![tinshell_applets::domains::DomainEvent::new(
            "onProfileChanged",
            serde_json::json!({"event": [true]}),
        )],
    }));
    app.backend = backend;
    app.models.performance.auto_mode = false;
    app.models.performance.profile_restored = true;
    app.models.performance.profile = "balanced".to_string();
    app.poll_backend(1_000);
    assert_eq!(app.models.performance.profile, "performance");
}

#[test]
fn backend_push_updates_refresh_workspace_wifi_and_tablet_models() {
    struct EventDomain {
        name: &'static str,
        events: Vec<tinshell_applets::domains::DomainEvent>,
    }
    impl tinshell_applets::domains::Domain for EventDomain {
        fn name(&self) -> &'static str {
            self.name
        }
        fn members(&self) -> &'static [&'static str] {
            match self.name {
                "workspaces" => &["onWorkspaceEvents", "fetchWorkspaceState"],
                "wifi" => &["subscribeWifiStatus", "wifiStatus"],
                "network" => &["netState"],
                _ => &[
                    "bluetoothStatus",
                    "adapterDiscovering",
                    "adapterExists",
                    "isBluetoothEnabled",
                ],
            }
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match (self.name, member) {
                ("wifi", "wifiStatus") => Ok(serde_json::json!({
                    "enabled": true, "connected": true, "signal": 80, "connectivity": "full"
                })),
                ("network", "netState") => Ok(serde_json::json!({
                    "downRing": 60, "upRing": 10
                })),
                ("bluetooth", "bluetoothStatus") => Ok(serde_json::json!({
                    "enabled": true, "connected": true
                })),
                ("bluetooth", "adapterDiscovering") => Ok(serde_json::json!(false)),
                ("bluetooth", "adapterExists") => Ok(serde_json::json!(true)),
                ("bluetooth", "isBluetoothEnabled") => Ok(serde_json::json!(true)),
                _ => Ok(serde_json::Value::Null),
            }
        }
        fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
            std::mem::take(&mut self.events)
        }
    }
    let mut app = app("events");
    let mut backend = Backend::empty();
    for name in ["workspaces", "wifi", "network", "bluetooth"] {
        let events = match name {
            "workspaces" => vec![tinshell_applets::domains::DomainEvent::new(
                "onWorkspaceEvents",
                serde_json::json!({"event": [7]}),
            )],
            "wifi" => vec![tinshell_applets::domains::DomainEvent::new(
                "subscribeWifiStatus",
                serde_json::json!({"event": [true]}),
            )],
            _ => Vec::new(),
        };
        backend.register_domain(Box::new(EventDomain { name, events }));
    }
    app.backend = backend;
    app.poll_backend(2_000);
    assert_eq!(app.models.workspaces.active, 7);
    assert!(app.models.wifi.enabled && app.models.wifi.connected);
    assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
}

#[test]
fn paused_media_idle_overflow_wakes_at_the_exact_threshold() {
    let mut models = crate::applet_live::LiveModels::new();
    models.media.no_player = false;
    models.media.playing = false;
    models.media.idle_overflowed = false;
    models.media.hidden = false;
    models.media.last_active_ms = Some(1_000.0);
    let mut config = crate::config::DockConfig::default();
    config.timing.media_idle_ms = 2_500.0;
    let deadline = models
        .next_deadline_ms(1_000.0, &config)
        .expect("paused media idle deadline");
    assert_eq!(deadline, 3_500.0);
    let mut backend = Backend::empty();
    models.tick(&mut backend, &config, 3_499);
    assert!(!models.media.idle_overflowed);
    assert!(!models.media.hidden);
    models.tick(&mut backend, &config, 3_500);
    assert!(models.media.idle_overflowed);
    assert!(models.media.hidden);
}

#[test]
fn media_progress_cadence_slows_quantized_when_closed_and_smooth_when_open() {
    let mut models = crate::applet_live::LiveModels::new();
    models.media.no_player = false;
    models.media.playing = true;
    models.media.hidden = false;
    models.media.visible = true;
    models.media.position_us = 0;
    models.media.length_us = 100_000_000;
    models.media.sampled_at_ms = 1_000.0;
    let config = crate::config::DockConfig::default();
    let mut backend = Backend::empty();

    models.tick(&mut backend, &config, 1_000);
    assert_eq!(models.media.progress_next_ms, Some(2_000.0));
    assert_eq!(models.media.progress(2_100.0), 0.01);
    assert_eq!(models.media.progress(2_400.0), 0.01);
    assert!(models.media.progress(2_500.0) > 0.01);

    models.media.panel_open = true;
    models.tick(&mut backend, &config, 1_060);
    assert_eq!(models.media.progress_next_ms, Some(1_110.0));
    assert!((models.media.progress(2_100.0) - 0.011).abs() < 1e-9);
    models.tick(&mut backend, &config, 1_110);
    assert_eq!(models.media.progress_next_ms, Some(1_160.0));

    models.media.panel_open = false;
    models.media.visible = false;
    models.tick(&mut backend, &config, 1_200);
    assert!(models.media.progress_next_ms.is_none());

    models.media.visible = true;
    models.media.hidden = true;
    models.tick(&mut backend, &config, 1_300);
    assert!(models.media.progress_next_ms.is_none());

    models.media.hidden = false;
    models.tick(&mut backend, &config, 1_400);
    assert_eq!(models.media.progress_next_ms, Some(2_400.0));
}

fn media_state_json(playing: bool, position_us: i64, length_us: i64) -> serde_json::Value {
    serde_json::json!({"event": [{
        "playing": playing,
        "noPlayer": false,
        "positionUs": position_us,
        "lengthUs": length_us,
        "player": "mpv",
        "title": "Track",
        "artist": "Artist",
        "sampledAtUs": 1
    }]})
}

fn media_absent_json() -> serde_json::Value {
    serde_json::json!({"event": [{
        "playing": false,
        "noPlayer": true,
        "positionUs": 0,
        "lengthUs": 0,
        "player": "",
        "title": "",
        "artist": "",
        "sampledAtUs": 1
    }]})
}

#[test]
fn media_skip_gap_keeps_applet_visible_and_genuine_removal_hides_at_grace_deadline() {
    use crate::applet_live::MEDIA_HIDE_GRACE_MS;
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    let mut backend = Backend::empty();
    models.apply_media_update(&media_state_json(true, 0, 100_000_000), &config, 1_000.0);
    models.media.visible = true;
    assert!(!models.media.hidden && !models.media.no_player);

    // A skip gap reports no player briefly; the applet stays visible and
    // schedules one hide deadline.
    models.apply_media_update(&media_absent_json(), &config, 2_000.0);
    assert!(!models.media.hidden);
    assert!(!models.media.no_player);
    assert!(models.media.playing);
    assert_eq!(
        models.media.hide_deadline_ms,
        Some(2_000.0 + MEDIA_HIDE_GRACE_MS)
    );
    assert_eq!(
        models.next_deadline_ms(2_000.0, &config),
        Some(2_000.0 + MEDIA_HIDE_GRACE_MS)
    );
    models.apply_media_update(&media_absent_json(), &config, 2_300.0);
    assert_eq!(
        models.media.hide_deadline_ms,
        Some(2_000.0 + MEDIA_HIDE_GRACE_MS),
        "repeated no-player polls must not push the deadline later"
    );
    models.tick(&mut backend, &config, 2_999);
    assert!(!models.media.hidden);

    // The next track returns before the deadline and cancels the hide.
    models.apply_media_update(&media_state_json(true, 0, 100_000_000), &config, 2_800.0);
    assert!(models.media.hide_deadline_ms.is_none());
    assert!(!models.media.hidden && !models.media.no_player);
    models.tick(&mut backend, &config, 3_500);
    assert!(!models.media.hidden);

    // Genuine player removal hides once the grace expires.
    models.apply_media_update(&media_absent_json(), &config, 4_000.0);
    models.tick(&mut backend, &config, 4_999);
    assert!(!models.media.hidden);
    models.tick(&mut backend, &config, 5_000);
    assert!(models.media.hidden);
    assert!(models.media.no_player);
    assert!(models.media.hide_deadline_ms.is_none());
    assert_eq!(models.media.position_us, 0);
    assert_eq!(models.media.length_us, 0);
    assert!(models.media.seek_motion.is_none());
}

#[test]
fn media_ring_sweeps_forward_and_backward_on_position_discontinuity_and_settles_idle() {
    use crate::applet_live::{MEDIA_SEEK_SWEEP_MS, MediaSeekDirection};
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    let mut backend = Backend::empty();
    models.apply_media_update(&media_state_json(true, 0, 100_000_000), &config, 1_000.0);
    models.media.visible = true;
    assert!(!models.media.hidden);
    models.tick(&mut backend, &config, 1_000);
    assert_eq!(models.media.progress_next_ms, Some(2_000.0));

    // Normal playback progress stays on the steady path.
    models.apply_media_update(
        &media_state_json(true, 1_000_000, 100_000_000),
        &config,
        2_000.0,
    );
    assert!(models.media.seek_motion.is_none());

    // A forward seek jumps past expected playback and sweeps the ring forward.
    models.apply_media_update(
        &media_state_json(true, 30_000_000, 100_000_000),
        &config,
        3_000.0,
    );
    let forward = models.media.seek_motion.expect("forward seek motion");
    assert_eq!(forward.direction, MediaSeekDirection::Forward);
    assert!(forward.from < forward.to);
    assert_eq!(forward.start_ms, 3_000.0);
    assert_eq!(forward.dur_ms, MEDIA_SEEK_SWEEP_MS);
    let expected_mid = forward.from + (forward.to - forward.from) * 0.875;
    assert!(
        (models.media.progress(3_000.0 + MEDIA_SEEK_SWEEP_MS / 2.0) - expected_mid).abs() < 1e-9
    );
    let deadline = models
        .media
        .seek_deadline_ms(3_000.0, config.timing.framerate);
    assert!(deadline.is_some_and(|value| value > 3_000.0 && value < 3_000.0 + MEDIA_SEEK_SWEEP_MS));
    models.tick(&mut backend, &config, 3_120);
    assert!(models.media.progress(3_120.0) > forward.from);
    models.tick(&mut backend, &config, 3_240);
    assert!(models.media.seek_motion.is_none());
    assert!(
        models
            .media
            .seek_deadline_ms(3_240.0, config.timing.framerate)
            .is_none()
    );

    // A backward seek shrinks the ring backward from the current progress.
    let before_back = models.media.progress(4_000.0);
    models.apply_media_update(
        &media_state_json(true, 5_000_000, 100_000_000),
        &config,
        4_000.0,
    );
    let backward = models.media.seek_motion.expect("backward seek motion");
    assert_eq!(backward.direction, MediaSeekDirection::Backward);
    assert!(backward.to < backward.from);
    assert!((backward.from - before_back).abs() < 1e-9);
    let expected_mid = backward.from + (backward.to - backward.from) * 0.875;
    assert!(
        (models.media.progress(4_000.0 + MEDIA_SEEK_SWEEP_MS / 2.0) - expected_mid).abs() < 1e-9
    );
    models.tick(&mut backend, &config, 4_240);
    assert!(models.media.seek_motion.is_none());
    assert!(
        models
            .media
            .seek_deadline_ms(4_240.0, config.timing.framerate)
            .is_none()
    );
}

#[test]
fn media_ring_scrub_restarts_from_the_animated_value_and_clears_when_hidden() {
    use crate::applet_live::MediaSeekDirection;
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    let mut backend = Backend::empty();
    models.apply_media_update(&media_state_json(true, 0, 100_000_000), &config, 1_000.0);
    models.media.visible = true;

    // First scrub jump forward, then a backward scrub while the sweep runs.
    models.apply_media_update(
        &media_state_json(true, 20_000_000, 100_000_000),
        &config,
        2_000.0,
    );
    assert_eq!(
        models.media.seek_motion.map(|motion| motion.direction),
        Some(MediaSeekDirection::Forward)
    );
    let animated = models.media.progress(2_100.0);
    models.apply_media_update(
        &media_state_json(true, 10_000_000, 100_000_000),
        &config,
        2_100.0,
    );
    let scrub = models.media.seek_motion.expect("backward scrub motion");
    assert_eq!(scrub.direction, MediaSeekDirection::Backward);
    assert!((scrub.from - animated).abs() < 1e-9);
    assert!(scrub.to < scrub.from);
    assert_eq!(scrub.start_ms, 2_100.0);

    // Another forward scrub retargets from the current animated point.
    let animated_mid = models.media.progress(2_160.0);
    models.apply_media_update(
        &media_state_json(true, 40_000_000, 100_000_000),
        &config,
        2_160.0,
    );
    let resumed = models.media.seek_motion.expect("resumed forward scrub");
    assert_eq!(resumed.direction, MediaSeekDirection::Forward);
    assert!((resumed.from - animated_mid).abs() < 1e-9);
    assert_eq!(resumed.start_ms, 2_160.0);

    // Hiding the applet clears the sweep and drops its animation deadline.
    assert!(
        models
            .media
            .seek_deadline_ms(2_160.0, config.timing.framerate)
            .is_some()
    );
    models.media.visible = false;
    models.tick(&mut backend, &config, 2_160);
    assert!(models.media.seek_motion.is_none());
    assert!(
        models
            .media
            .seek_deadline_ms(2_160.0, config.timing.framerate)
            .is_none()
    );
}

#[test]
fn media_pause_and_resume_do_not_start_ring_sweep_but_paused_seek_does() {
    let mut models = crate::applet_live::LiveModels::new();
    let config = crate::config::DockConfig::default();
    let mut backend = Backend::empty();
    models.apply_media_update(
        &media_state_json(true, 10_000_000, 100_000_000),
        &config,
        1_000.0,
    );
    models.media.visible = true;
    models.apply_media_update(
        &media_state_json(false, 11_000_000, 100_000_000),
        &config,
        2_000.0,
    );
    assert!(!models.media.playing);
    assert!(models.media.seek_motion.is_none());

    models.apply_media_update(
        &media_state_json(false, 11_000_000, 100_000_000),
        &config,
        3_000.0,
    );
    assert!(models.media.seek_motion.is_none());
    models.apply_media_update(
        &media_state_json(true, 11_000_000, 100_000_000),
        &config,
        4_000.0,
    );
    assert!(models.media.playing);
    assert!(models.media.seek_motion.is_none());

    // A seek while paused still sweeps and settles on frame deadlines.
    models.apply_media_update(
        &media_state_json(false, 30_000_000, 100_000_000),
        &config,
        5_000.0,
    );
    let motion = models.media.seek_motion.expect("paused seek motion");
    assert_eq!(
        motion.direction,
        crate::applet_live::MediaSeekDirection::Forward
    );
    assert!(
        models
            .media
            .seek_deadline_ms(5_000.0, config.timing.framerate)
            .is_some()
    );
    models.tick(&mut backend, &config, 5_000);
    models.tick(&mut backend, &config, 5_240);
    assert!(models.media.seek_motion.is_none());
    assert!(
        models
            .media
            .seek_deadline_ms(5_240.0, config.timing.framerate)
            .is_none()
    );
}

#[test]
fn noop_polls_do_not_start_easing_or_arm_deadlines() {
    use std::sync::{Arc, Mutex};
    struct CpuDomain {
        cpu: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for CpuDomain {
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
            Ok(match member {
                "cpuUtilization" => serde_json::json!(*self.cpu.lock().unwrap()),
                "ramUtilization" => serde_json::json!(28.0),
                "cpuTemperature" => serde_json::json!(43.75),
                _ => serde_json::Value::Null,
            })
        }
    }
    struct NetDomain {
        down: Arc<Mutex<f64>>,
        up: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for NetDomain {
        fn name(&self) -> &'static str {
            "network"
        }
        fn members(&self) -> &'static [&'static str] {
            &["netState"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(serde_json::json!({
                "downRing": *self.down.lock().unwrap(),
                "upRing": *self.up.lock().unwrap()
            }))
        }
    }
    let config = crate::config::DockConfig::default();
    let cpu = Arc::new(Mutex::new(7.0));
    let down = Arc::new(Mutex::new(10.0));
    let up = Arc::new(Mutex::new(20.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(CpuDomain {
        cpu: Arc::clone(&cpu),
    }));
    backend.register_domain(Box::new(NetDomain {
        down: Arc::clone(&down),
        up: Arc::clone(&up),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    models.wifi.hidden = false;
    models.refresh_group(&mut backend, &config, "performance", 0, None, None);
    assert_eq!(models.performance.cpu, 7.0);
    assert!(!models.performance.cpu_smoother.is_running());
    assert!(models.performance.temp_tick.next_deadline_ms().is_none());
    models.refresh_group(&mut backend, &config, "performance", 3_000, None, None);
    assert!(!models.performance.cpu_smoother.is_running());
    assert!(
        models.performance.temp_tick.next_deadline_ms().is_none(),
        "identical temperature polls must not arm easing"
    );
    models.refresh_group(&mut backend, &config, "wifi.net", 0, None, None);
    assert!(!models.wifi.down_smoother.is_running());
    models.refresh_group(&mut backend, &config, "wifi.net", 1_500, None, None);
    assert!(
        !models.wifi.down_smoother.is_running() && !models.wifi.up_smoother.is_running(),
        "identical network polls must not start easing"
    );
    assert!(
        models.wifi.down_smoother.next_deadline_ms().is_none()
            && models.wifi.up_smoother.next_deadline_ms().is_none()
    );
    *cpu.lock().unwrap() = 55.0;
    models.refresh_group(&mut backend, &config, "performance", 6_000, None, None);
    assert!(
        models.performance.cpu_smoother.is_running(),
        "real value change keeps full smooth easing"
    );
    *down.lock().unwrap() = 80.0;
    models.refresh_group(&mut backend, &config, "wifi.net", 3_000, None, None);
    assert!(models.wifi.down_smoother.is_running());
}

#[test]
fn hidden_applets_arm_no_easing_deadlines() {
    use std::sync::{Arc, Mutex};
    struct ConstantNet {
        down: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for ConstantNet {
        fn name(&self) -> &'static str {
            "network"
        }
        fn members(&self) -> &'static [&'static str] {
            &["netState"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(serde_json::json!({
                "downRing": *self.down.lock().unwrap(),
                "upRing": 0.0
            }))
        }
    }
    let config = crate::config::DockConfig::default();
    let down = Arc::new(Mutex::new(10.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(ConstantNet {
        down: Arc::clone(&down),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    models.wifi.hidden = false;
    models.refresh_group(&mut backend, &config, "wifi.net", 0, None, None);
    *down.lock().unwrap() = 80.0;
    models.refresh_group(&mut backend, &config, "wifi.net", 1_500, None, None);
    assert!(models.wifi.down_smoother.is_running());
    assert!(models.next_deadline_ms(1_500.0, &config).is_some());
    models.wifi.hidden = true;
    assert!(
        models.next_deadline_ms(1_500.0, &config).is_none(),
        "hidden wifi must not arm smoother deadlines"
    );
    models.tick(&mut backend, &config, 1_500);
    assert!(!models.wifi.down_smoother.is_running());

    models
        .battery
        .wattage_tick
        .update(Some(10.0), true, 0.0, &config);
    models
        .battery
        .wattage_tick
        .update(Some(20.0), true, 0.0, &config);
    assert!(models.battery.wattage_tick.next_deadline_ms().is_some());
    models.battery.visible = false;
    assert!(models.next_deadline_ms(0.0, &config).is_none());
    models.tick(&mut backend, &config, 16);
    assert!(models.battery.wattage_tick.next_deadline_ms().is_none());

    models.performance.visible = true;
    models
        .performance
        .cpu_smoother
        .kick(Some(40.0), 0.0, config.timing.framerate, 2.0, true);
    models
        .performance
        .cpu_smoother
        .kick(Some(60.0), 0.0, config.timing.framerate, 2.0, true);
    assert!(models.performance.cpu_smoother.is_running());
    models.performance.visible = false;
    assert!(models.next_deadline_ms(0.0, &config).is_none());
    models.tick(&mut backend, &config, 16);
    assert!(!models.performance.cpu_smoother.is_running());
}

#[test]
fn wifi_net_arm_uses_configured_scale_and_glides_rings() {
    use std::sync::{Arc, Mutex};
    struct NetDomain {
        calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
        down: Arc<Mutex<f64>>,
        up: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for NetDomain {
        fn name(&self) -> &'static str {
            "network"
        }
        fn members(&self) -> &'static [&'static str] {
            &["netState"]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push((
                member.to_string(),
                args.first().cloned().unwrap_or_default(),
            ));
            Ok(serde_json::json!({
                "downRing": *self.down.lock().unwrap(),
                "upRing": *self.up.lock().unwrap()
            }))
        }
    }
    struct WifiDomain {
        calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    }
    impl tinshell_applets::domains::Domain for WifiDomain {
        fn name(&self) -> &'static str {
            "wifi"
        }
        fn members(&self) -> &'static [&'static str] {
            &["wifiStatus"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            self.calls
                .lock()
                .unwrap()
                .push((member.to_string(), serde_json::Value::Null));
            Ok(serde_json::json!({
                "enabled": true, "connected": true, "signal": 80, "connectivity": "full"
            }))
        }
    }
    let mut app = app("wifi-net");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let down = Arc::new(Mutex::new(10.0));
    let up = Arc::new(Mutex::new(20.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(NetDomain {
        calls: calls.clone(),
        down: down.clone(),
        up: up.clone(),
    }));
    backend.register_domain(Box::new(WifiDomain {
        calls: calls.clone(),
    }));
    app.backend = backend;
    app.models.wifi.down_smoother = tinshell_draw::RingSmoother::new();
    app.models.wifi.up_smoother = tinshell_draw::RingSmoother::new();
    app.typed_config.appearance.wifi.floor = 1234.0;
    app.typed_config.appearance.wifi.window = 12.0;
    let config = app.typed_config.clone();
    app.models
        .refresh_group(&mut app.backend, &config, "wifi", 0, None, None);
    assert_eq!(app.models.wifi.down_ring, 10.0);
    assert_eq!(app.models.wifi.up_ring, 20.0);
    calls.lock().unwrap().clear();
    *down.lock().unwrap() = 80.0;
    *up.lock().unwrap() = 60.0;
    app.models
        .refresh_group(&mut app.backend, &config, "wifi.net", 1500, None, None);
    let recorded = calls.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1, "only network netState refreshes");
    assert_eq!(recorded[0].0, "netState");
    assert_eq!(recorded[0].1["floor"], serde_json::json!(1234.0));
    assert_eq!(recorded[0].1["windowSeconds"], serde_json::json!(12.0));
    assert!(app.models.wifi.down_smoother.is_running());
    assert_eq!(app.models.wifi.down_smoother.value(), 10.0);
    let mut intermediate = 0usize;
    while let Some(next) = app.models.wifi.down_smoother.next_deadline_ms() {
        app.models
            .wifi
            .down_smoother
            .tick(next, config.timing.framerate, 500.0, true);
        if app.models.wifi.down_smoother.value() > 10.0
            && app.models.wifi.down_smoother.value() < 80.0
        {
            intermediate += 1;
        }
    }
    assert!(intermediate >= 3);
    assert_eq!(app.models.wifi.down_smoother.value(), 80.0);
}

#[test]
fn bluetooth_net_arm_uses_default_scale_and_glides_rings() {
    use std::sync::{Arc, Mutex};
    struct BluetoothDomain {
        calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
        down: Arc<Mutex<f64>>,
        up: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for BluetoothDomain {
        fn name(&self) -> &'static str {
            "bluetooth"
        }
        fn members(&self) -> &'static [&'static str] {
            &[
                "bluetoothStatus",
                "adapterDiscovering",
                "adapterExists",
                "bluetoothEnabledStore.get",
                "bluetoothRate",
            ]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push((
                member.to_string(),
                args.first().cloned().unwrap_or_default(),
            ));
            Ok(match member {
                "bluetoothStatus" => serde_json::json!({"enabled": true, "connected": true}),
                "adapterDiscovering" => serde_json::json!(false),
                "adapterExists" => serde_json::json!(true),
                "bluetoothEnabledStore.get" => serde_json::json!(true),
                "bluetoothRate" => serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": *self.up.lock().unwrap()
                }),
                _ => serde_json::Value::Null,
            })
        }
    }
    let mut app = app("bt-net");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let down = Arc::new(Mutex::new(10.0));
    let up = Arc::new(Mutex::new(20.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(BluetoothDomain {
        calls: calls.clone(),
        down: down.clone(),
        up: up.clone(),
    }));
    app.backend = backend;
    let config = app.typed_config.clone();
    app.models
        .refresh_group(&mut app.backend, &config, "bluetooth", 0, None, None);
    assert_eq!(app.models.bluetooth.down_ring, 10.0);
    assert_eq!(app.models.bluetooth.up_ring, 20.0);
    let sample = app.models.step_sample("bluetooth", &config, 0.0, 0.0, None);
    match sample.icon {
        crate::live::StepIcon::Bluetooth {
            glyph,
            down_ring,
            up_ring,
        } => {
            assert_eq!(glyph, "bluetoothConnected");
            assert_eq!(down_ring, 10.0);
            assert_eq!(up_ring, 20.0);
        }
        other => panic!("unexpected bluetooth icon {other:?}"),
    }
    calls.lock().unwrap().clear();
    *down.lock().unwrap() = 80.0;
    *up.lock().unwrap() = 60.0;
    app.models
        .refresh_group(&mut app.backend, &config, "bluetooth.net", 1500, None, None);
    let recorded = calls.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1, "only bluetoothRate refreshes");
    assert_eq!(recorded[0].0, "bluetoothRate");
    assert_eq!(
        recorded[0].1["floor"],
        serde_json::json!(tinshell_applets::domains::bluetooth::RATE_DEFAULT_FLOOR)
    );
    assert_eq!(
        recorded[0].1["windowSeconds"],
        serde_json::json!(tinshell_applets::domains::bluetooth::RATE_DEFAULT_WINDOW_SECONDS)
    );
    assert!(app.models.bluetooth.down_smoother.is_running());
    assert_eq!(app.models.bluetooth.down_smoother.value(), 10.0);
    let mut intermediate = 0usize;
    while let Some(next) = app.models.bluetooth.down_smoother.next_deadline_ms() {
        app.models
            .bluetooth
            .down_smoother
            .tick(next, config.timing.framerate, 500.0, true);
        if app.models.bluetooth.down_smoother.value() > 10.0
            && app.models.bluetooth.down_smoother.value() < 80.0
        {
            intermediate += 1;
        }
    }
    assert!(intermediate >= 3);
    assert_eq!(app.models.bluetooth.down_smoother.value(), 80.0);
}

#[test]
fn wifi_and_bluetooth_rate_rings_decay_to_zero_on_frame_deadlines() {
    use std::sync::{Arc, Mutex};

    struct WifiNetDomain {
        down: Arc<Mutex<f64>>,
        up: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for WifiNetDomain {
        fn name(&self) -> &'static str {
            "network"
        }
        fn members(&self) -> &'static [&'static str] {
            &["netState"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(serde_json::json!({
                "downRing": *self.down.lock().unwrap(),
                "upRing": *self.up.lock().unwrap()
            }))
        }
    }
    struct BluetoothRateDomain {
        down: Arc<Mutex<f64>>,
        up: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for BluetoothRateDomain {
        fn name(&self) -> &'static str {
            "bluetooth"
        }
        fn members(&self) -> &'static [&'static str] {
            &["bluetoothRate"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(serde_json::json!({
                "downRing": *self.down.lock().unwrap(),
                "upRing": *self.up.lock().unwrap()
            }))
        }
    }

    let config = crate::config::DockConfig::default();
    let wifi_down = Arc::new(Mutex::new(80.0));
    let wifi_up = Arc::new(Mutex::new(60.0));
    let bt_down = Arc::new(Mutex::new(80.0));
    let bt_up = Arc::new(Mutex::new(60.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(WifiNetDomain {
        down: Arc::clone(&wifi_down),
        up: Arc::clone(&wifi_up),
    }));
    backend.register_domain(Box::new(BluetoothRateDomain {
        down: Arc::clone(&bt_down),
        up: Arc::clone(&bt_up),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    models.wifi.hidden = false;
    models.bluetooth.hidden = false;
    models.refresh_group(&mut backend, &config, "wifi.net", 0, None, None);
    models.refresh_group(&mut backend, &config, "bluetooth.net", 0, None, None);
    assert_eq!(models.wifi.down_ring, 80.0);
    assert_eq!(models.wifi.up_ring, 60.0);
    assert_eq!(models.bluetooth.down_ring, 80.0);
    assert_eq!(models.bluetooth.up_ring, 60.0);

    *wifi_down.lock().unwrap() = 0.0;
    *wifi_up.lock().unwrap() = 0.0;
    *bt_down.lock().unwrap() = 0.0;
    *bt_up.lock().unwrap() = 0.0;
    models.refresh_group(&mut backend, &config, "wifi.net", 1500, None, None);
    models.refresh_group(&mut backend, &config, "bluetooth.net", 1500, None, None);
    assert_eq!(models.wifi.down_ring, 80.0, "wifi must not snap to zero");
    assert_eq!(
        models.bluetooth.down_ring, 80.0,
        "bluetooth must not snap to zero"
    );
    assert!(models.wifi.down_smoother.is_running());
    assert!(models.wifi.up_smoother.is_running());
    assert!(models.bluetooth.down_smoother.is_running());
    assert!(models.bluetooth.up_smoother.is_running());
    assert!(models.next_deadline_ms(1500.0, &config).is_some());

    let mut now = 1500u64;
    let mut frames = 0usize;
    let mut wifi_down_steps = 0usize;
    let mut wifi_up_steps = 0usize;
    let mut bt_down_steps = 0usize;
    let mut bt_up_steps = 0usize;
    while let Some(next) = models.next_deadline_ms(now as f64, &config) {
        let tick_ms = next.ceil() as u64;
        models.tick(&mut backend, &config, tick_ms);
        now = tick_ms.max(now + 1);
        if models.wifi.down_ring > 0.0 && models.wifi.down_ring < 80.0 {
            wifi_down_steps += 1;
        }
        if models.wifi.up_ring > 0.0 && models.wifi.up_ring < 60.0 {
            wifi_up_steps += 1;
        }
        if models.bluetooth.down_ring > 0.0 && models.bluetooth.down_ring < 80.0 {
            bt_down_steps += 1;
        }
        if models.bluetooth.up_ring > 0.0 && models.bluetooth.up_ring < 60.0 {
            bt_up_steps += 1;
        }
        frames += 1;
        assert!(frames < 500, "ring decay did not settle");
        if !models.wifi.down_smoother.is_running()
            && !models.wifi.up_smoother.is_running()
            && !models.bluetooth.down_smoother.is_running()
            && !models.bluetooth.up_smoother.is_running()
        {
            break;
        }
    }
    assert!(
        wifi_down_steps >= 3,
        "wifi down decay frames {wifi_down_steps}"
    );
    assert!(wifi_up_steps >= 3, "wifi up decay frames {wifi_up_steps}");
    assert!(
        bt_down_steps >= 3,
        "bluetooth down decay frames {bt_down_steps}"
    );
    assert!(bt_up_steps >= 3, "bluetooth up decay frames {bt_up_steps}");
    assert_eq!(models.wifi.down_ring, 0.0);
    assert_eq!(models.wifi.up_ring, 0.0);
    assert_eq!(models.bluetooth.down_ring, 0.0);
    assert_eq!(models.bluetooth.up_ring, 0.0);
    assert!(models.next_deadline_ms(now as f64, &config).is_none());

    *wifi_down.lock().unwrap() = 80.0;
    *wifi_up.lock().unwrap() = 60.0;
    *bt_down.lock().unwrap() = 80.0;
    *bt_up.lock().unwrap() = 60.0;
    models.refresh_group(&mut backend, &config, "wifi.net", now, None, None);
    models.refresh_group(&mut backend, &config, "bluetooth.net", now, None, None);
    assert_eq!(models.wifi.down_ring, 0.0);
    assert_eq!(models.bluetooth.down_ring, 0.0);
    assert!(models.wifi.down_smoother.is_running());
    assert!(models.bluetooth.down_smoother.is_running());
    let next = models.next_deadline_ms(now as f64, &config).unwrap();
    models.tick(&mut backend, &config, next.ceil() as u64);
    assert!(models.wifi.down_ring > 0.0 && models.wifi.down_ring < 80.0);
    assert!(models.wifi.up_ring > 0.0 && models.wifi.up_ring < 60.0);
    assert!(models.bluetooth.down_ring > 0.0 && models.bluetooth.down_ring < 80.0);
    assert!(models.bluetooth.up_ring > 0.0 && models.bluetooth.up_ring < 60.0);
}

#[test]
fn bluetooth_net_hidden_applet_arms_no_easing_deadline() {
    use std::sync::{Arc, Mutex};
    struct RateDomain {
        down: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for RateDomain {
        fn name(&self) -> &'static str {
            "bluetooth"
        }
        fn members(&self) -> &'static [&'static str] {
            &["bluetoothRate"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(serde_json::json!({
                "downRing": *self.down.lock().unwrap(),
                "upRing": 0.0
            }))
        }
    }
    let config = crate::config::DockConfig::default();
    let down = Arc::new(Mutex::new(10.0));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(RateDomain {
        down: Arc::clone(&down),
    }));
    let mut models = crate::applet_live::LiveModels::new();
    models.bluetooth.hidden = false;
    models.refresh_group(&mut backend, &config, "bluetooth.net", 0, None, None);
    *down.lock().unwrap() = 80.0;
    models.refresh_group(&mut backend, &config, "bluetooth.net", 1_500, None, None);
    assert!(models.bluetooth.down_smoother.is_running());
    assert!(models.next_deadline_ms(1_500.0, &config).is_some());
    models.bluetooth.hidden = true;
    assert!(
        models.next_deadline_ms(1_500.0, &config).is_none(),
        "hidden bluetooth must not arm smoother deadlines"
    );
    models.tick(&mut backend, &config, 1_500);
    assert!(!models.bluetooth.down_smoother.is_running());
}

#[test]
fn performance_rings_glide_with_deadband_and_profile_arm_switches() {
    use std::sync::{Arc, Mutex};
    struct CpuDomain {
        cpu: Arc<Mutex<f64>>,
        ram: Arc<Mutex<f64>>,
    }
    impl tinshell_applets::domains::Domain for CpuDomain {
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
            match member {
                "cpuUtilization" => Ok(serde_json::json!(*self.cpu.lock().unwrap())),
                "ramUtilization" => Ok(serde_json::json!(*self.ram.lock().unwrap())),
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    struct ProfileDomain {
        auto: bool,
        writes: Arc<Mutex<Vec<(String, String)>>>,
    }
    impl tinshell_applets::domains::Domain for ProfileDomain {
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
                "readProfile" => Ok(serde_json::json!("balanced")),
                "profileStore.get"
                    if args.first().and_then(|v| v.as_str()) == Some("autoProfile") =>
                {
                    Ok(serde_json::json!(self.auto))
                }
                "writeProfile" => {
                    self.writes.lock().unwrap().push((
                        member.to_string(),
                        args.first()
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    ));
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    struct FsDomain;
    impl tinshell_applets::domains::Domain for FsDomain {
        fn name(&self) -> &'static str {
            "fs"
        }
        fn members(&self) -> &'static [&'static str] {
            &["readFileAsync"]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            if member == "readFileAsync" {
                return Ok(serde_json::json!("0"));
            }
            Ok(serde_json::Value::Null)
        }
    }
    let mut app = app("perf-smooth");
    let cpu = Arc::new(Mutex::new(20.0));
    let ram = Arc::new(Mutex::new(40.0));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(CpuDomain {
        cpu: cpu.clone(),
        ram: ram.clone(),
    }));
    backend.register_domain(Box::new(ProfileDomain {
        auto: true,
        writes: writes.clone(),
    }));
    backend.register_domain(Box::new(FsDomain));
    app.backend = backend;
    app.models.performance.visible = true;
    app.models.performance.cpu_smoother = tinshell_draw::RingSmoother::new();
    app.models.performance.ram_smoother = tinshell_draw::RingSmoother::new();
    let config = app.typed_config.clone();
    app.models
        .refresh_group(&mut app.backend, &config, "performance", 0, None, None);
    assert_eq!(app.models.performance.cpu_smoother.value(), 20.0);
    *cpu.lock().unwrap() = 60.0;
    *ram.lock().unwrap() = 41.5;
    app.models
        .refresh_group(&mut app.backend, &config, "performance", 3000, None, None);
    assert!(app.models.performance.cpu_smoother.is_running());
    assert!(
        !app.models.performance.ram_smoother.is_running(),
        "RAM moves inside the 2.0 deadband"
    );
    let mut intermediate = 0usize;
    while let Some(next) = app.models.performance.cpu_smoother.next_deadline_ms() {
        app.models.performance.cpu_smoother.tick(
            next,
            config.timing.framerate,
            config.timing.poll["cpu"],
            true,
        );
        let value = app.models.performance.cpu_smoother.value();
        if value > 20.0 && value < 60.0 {
            intermediate += 1;
        }
    }
    assert!(intermediate >= 5);
    assert_eq!(app.models.performance.cpu_smoother.value(), 60.0);

    app.models.performance.auto_mode = true;
    app.models.performance.profile = "balanced".to_string();
    app.models.refresh_group(
        &mut app.backend,
        &config,
        "performance.profile",
        4000,
        None,
        None,
    );
    assert!(
        writes
            .lock()
            .unwrap()
            .iter()
            .any(|(_, profile)| profile == "power-saver"),
        "auto profile switches on the 1 s arm"
    );
}

#[test]
fn battery_charge_counter_writes_zero_and_resumes_stale_stamp_from_temp_file() {
    use std::sync::{Arc, Mutex};
    struct BatteryDomain {
        path: std::path::PathBuf,
        status: Arc<Mutex<String>>,
    }
    impl tinshell_applets::domains::Domain for BatteryDomain {
        fn name(&self) -> &'static str {
            "battery"
        }
        fn members(&self) -> &'static [&'static str] {
            &[
                "batteryState",
                "chargeThresholdStore.get",
                "chargeThresholdStore.set",
                "pluggedSinceStore.get",
                "pluggedSinceStore.set",
            ]
        }
        fn call(
            &mut self,
            member: &str,
            args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "batteryState" => Ok(serde_json::json!({
                    "percentage": 80.0,
                    "wattage": null,
                    "status": self.status.lock().unwrap().clone()
                })),
                "pluggedSinceStore.get" => {
                    let raw = std::fs::read_to_string(&self.path).unwrap_or_default();
                    let value = serde_json::from_str::<serde_json::Value>(&raw)
                        .ok()
                        .and_then(|doc| doc.get("pluggedSince").cloned())
                        .unwrap_or(serde_json::Value::Null);
                    Ok(value)
                }
                "pluggedSinceStore.set" => {
                    let value = args.get(1).cloned().unwrap_or(serde_json::Value::Null);
                    let doc = serde_json::json!({"version": 1, "pluggedSince": value});
                    std::fs::write(&self.path, doc.to_string()).unwrap();
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    let dir = std::env::temp_dir().join(format!("tinshell-dock-machine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plugged-since");
    std::fs::write(
        &path,
        serde_json::json!({"version": 1, "pluggedSince": 1000000}).to_string(),
    )
    .unwrap();
    let status = Arc::new(Mutex::new("Full".to_string()));
    let mut app = app("battery-counter");
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(BatteryDomain {
        path: path.clone(),
        status: status.clone(),
    }));
    app.backend = backend;
    app.models.battery.charge_loaded = false;
    let config = app.typed_config.clone();
    app.models
        .refresh_group(&mut app.backend, &config, "battery", 0, None, None);
    assert!(app.models.battery.plugged_idle);
    let stored = |path: &std::path::Path| -> f64 {
        let raw = std::fs::read_to_string(path).unwrap();
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["pluggedSince"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(stored(&path), 1_000_000.0, "stale stamp resumed on entry");
    *status.lock().unwrap() = "Discharging".to_string();
    app.models
        .refresh_group(&mut app.backend, &config, "battery", 1000, None, None);
    assert!(
        !app.models.battery.plugged_idle,
        "status={} stored={} counter_active={}",
        app.models.battery.status,
        stored(&path),
        app.models.battery.charge_counter.active()
    );
    assert_eq!(stored(&path), 0.0, "leaving plugged-idle clears the stamp");
    *status.lock().unwrap() = "Full".to_string();
    app.models
        .refresh_group(&mut app.backend, &config, "battery", 2000, None, None);
    assert!(app.models.battery.plugged_idle);
    let restarted = stored(&path);
    assert!(
        restarted > 1_000_000_000.0,
        "fresh start after clear: {restarted}"
    );
    app.models.tick(&mut app.backend, &config, 3000);
    assert!(app.models.battery.counter.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clock_transients_follow_backend_events_and_cross_fade_notches_and_text() {
    let mut app = app("clock-fades");
    app.apply_overflow_mode(OverflowMode::Hide);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 40.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        0.0,
    );
    app.apply_brightness_screen(20.0, 0.0);
    app.seed_clock_lanes();
    app.update_clock_readouts(0);
    let update = BackendUpdate {
        domain: "volume".to_string(),
        member: "volumeState".to_string(),
        value: serde_json::json!({
            "available": true,
            "volume": 70.0,
            "muted": false,
            "kind": "speaker"
        }),
    };
    app.apply_backend_update(&update, 500);
    app.update_clock_readouts(500);
    assert_eq!(app.clock.readout.as_deref(), Some("70"));
    assert_eq!(
        app.clock_lanes.transient.as_ref().map(|t| t.source),
        Some(ReadoutSource::Volume)
    );
    app.apply_brightness_screen(20.0, 0.0);
    app.update_clock_readouts(100);
    app.apply_brightness_screen(60.0, 200.0);
    app.update_clock_readouts(700);
    let text_layers = app.clock.text_layers.as_ref().cloned().unwrap();
    assert_eq!(text_layers.len(), 2, "volume -> brightness text cross-fade");
    assert!(text_layers.iter().any(|layer| layer.alpha < 1.0));
    let notch_layers = app.clock.notch_layers.as_ref().cloned().unwrap();
    assert_eq!(notch_layers.len(), 2, "notch colour cross-fade");
    assert!(notch_layers.iter().any(|layer| layer.alpha < 1.0));
    app.update_clock_readouts(700.0 as u64 + 200);
    assert_eq!(app.clock.text_layers.as_ref().unwrap().len(), 1);
    assert_eq!(app.clock.notch_layers.as_ref().unwrap().len(), 1);
}

#[test]
fn overflow_volume_transient_uses_bluetooth_ring_colour() {
    let mut app = app("clock-bluetooth-colour");
    app.apply_overflow_mode(OverflowMode::Hide);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 40.0,
            muted: false,
            kind: SpeakerKind::Bluetooth,
        },
        0.0,
    );
    app.seed_clock_lanes();
    app.update_clock_readouts(0);
    let update = BackendUpdate {
        domain: "volume".to_string(),
        member: "volumeState".to_string(),
        value: serde_json::json!({
            "available": true,
            "volume": 70.0,
            "muted": false,
            "kind": "bluetooth"
        }),
    };
    app.apply_backend_update(&update, 500);
    app.update_clock_readouts(500);
    let transient = app
        .clock_lanes
        .transient
        .as_ref()
        .expect("volume transient");
    let colours = &app.typed_config.appearance.ring_colours;
    assert_eq!(
        transient.colour,
        colours.volume_by_type.get("bluetooth").copied().unwrap()
    );
    assert_ne!(
        transient.colour,
        colours.volume_by_type.get("speaker").copied().unwrap()
    );
}

#[test]
fn overflow_volume_device_swap_arms_ring_colour_and_transitions() {
    let mut app = app("clock-device-swap-colour");
    app.apply_overflow_mode(OverflowMode::Hide);
    app.apply_volume_state(
        &VolumeState {
            available: true,
            volume: 40.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        },
        0.0,
    );
    app.seed_clock_lanes();
    app.update_clock_readouts(0);
    assert!(app.clock_lanes.transient.is_none());
    let battery_band = app.clock.notch.as_ref().expect("initial notch").1[0].colour;

    let colours = &app.typed_config.appearance.ring_colours;
    let speaker = colours.volume_by_type.get("speaker").copied().unwrap();
    let bluetooth = colours.volume_by_type.get("bluetooth").copied().unwrap();
    let usb = colours.volume_by_type.get("usb").copied().unwrap();
    assert_ne!(speaker, bluetooth);

    let push_kind = |app: &mut DockApp, kind: &str, now_ms: u64| {
        app.apply_backend_update(
            &BackendUpdate {
                domain: "volume".to_string(),
                member: "volumeState".to_string(),
                value: serde_json::json!({
                    "available": true,
                    "volume": 40.0,
                    "muted": false,
                    "kind": kind
                }),
            },
            now_ms,
        );
        app.update_clock_readouts(now_ms);
    };

    push_kind(&mut app, "bluetooth", 500);
    let transient = app.clock_lanes.transient.as_ref().expect("swap transient");
    assert_eq!(transient.colour, bluetooth);
    assert_eq!(app.clock.readout.as_deref(), Some("40"));
    let notch = app.clock.notch.as_ref().expect("swap notch");
    assert_eq!(notch.1.len(), 1);
    assert_eq!(notch.1[0].colour, bluetooth);
    let layers = app.clock.notch_layers.as_ref().expect("notch layers");
    assert!(
        layers
            .iter()
            .any(|layer| layer.bands.len() == 1 && layer.bands[0].colour == bluetooth)
    );
    let fade_ms = app.typed_config.timing.fade_anim;
    app.update_clock_readouts(500 + (fade_ms * 0.5).round() as u64);
    let mid_layers = app.clock.notch_layers.as_ref().expect("mid fade layers");
    assert!(mid_layers.iter().any(|layer| {
        layer.bands.len() == 1 && layer.bands[0].colour == bluetooth && layer.alpha > 0.0
    }));
    assert!(mid_layers.iter().any(|layer| {
        layer.bands.iter().any(|band| band.colour == battery_band) && layer.alpha > 0.0
    }));

    let hold = app.typed_config.appearance.clock.transient_hold_ms as u64;
    app.update_clock_readouts(500 + hold + 1);
    assert!(app.clock_lanes.transient.is_none());
    let battery_bands: Vec<_> = app
        .clock
        .notch
        .as_ref()
        .expect("battery notch")
        .1
        .iter()
        .map(|band| band.colour)
        .collect();
    assert!(!battery_bands.contains(&bluetooth));

    push_kind(&mut app, "usb", 500 + hold + 2);
    let usb_transient = app
        .clock_lanes
        .transient
        .as_ref()
        .expect("usb swap transient");
    assert_eq!(usb_transient.colour, usb);
    assert_ne!(usb_transient.colour, bluetooth);
    let usb_bands = &app.clock.notch.as_ref().expect("usb notch").1;
    assert_eq!(usb_bands.len(), 1);
    assert_eq!(usb_bands[0].colour, usb);
}

#[test]
fn overflow_readout_updates_continuously_for_rapid_volume_and_brightness_events() {
    let time = DialTime::fixed(10, 30, 0);
    for mode in [OverflowMode::Hide, OverflowMode::Auto] {
        let mut script = ScriptBackend::new();
        let mut app = app(&format!("readout-sequence-{mode:?}"));
        app.backend = script.backend(&[
            ("volume", &["volumeState", "setVolume"]),
            ("brightness", &["brightnessState", "setScreenBrightness"]),
        ]);
        hold_all_poll_deadlines(&mut app, 1_000_000);
        app.apply_overflow_mode(mode);
        let push_volume = |script: &ScriptBackend, volume: f64| {
            script.push(
                "volume",
                "volumeState",
                serde_json::json!({
                    "available": true,
                    "volume": volume,
                    "muted": false,
                    "kind": "speaker"
                }),
            );
        };
        let push_brightness = |script: &ScriptBackend, screen: f64| {
            script.push(
                "brightness",
                "brightnessState",
                serde_json::json!({"screen": screen}),
            );
        };
        let painted_lines = |app: &DockApp| -> Vec<String> {
            app.clock
                .text_layers
                .as_ref()
                .and_then(|layers| layers.last())
                .map(|layer| layer.lines.clone())
                .unwrap_or_default()
        };

        // Seed both lanes silently: the first reading after mount is not an adjustment.
        push_volume(&script, 50.0);
        push_brightness(&script, 80.0);
        app.tick_with_clock(0, Some(time.clone()));
        assert!(app.clock.readout.is_none());
        assert_eq!(app.clock_lanes.volume_baseline, Some(50.0));
        assert_eq!(app.clock_lanes.brightness_baseline, Some(80.0));

        // Rapid key-bind style volume steps down to 0 then up to 100.
        let mut now = 500;
        let mut last: Option<f64> = None;
        for volume in [40.0, 30.0, 20.0, 0.0] {
            push_volume(&script, volume);
            app.tick_with_clock(now, Some(time.clone()));
            let readout = app.clock.readout.clone().expect("volume readout");
            assert_eq!(painted_lines(&app), vec![readout.clone()]);
            assert!(!readout.is_empty());
            let (notch, _) = app.clock.notch.clone().expect("volume notch");
            if let Some(previous) = last {
                assert!(
                    notch <= previous + 1e-6,
                    "volume notch rose from {previous} to {notch} in {mode:?}"
                );
            }
            last = Some(notch);
            now += 16;
        }
        for _ in 0..120 {
            app.tick_with_clock(now, Some(time.clone()));
            now += 16;
        }
        assert_eq!(app.clock.readout.as_deref(), Some("0"));
        assert_eq!(painted_lines(&app), vec!["0"]);

        push_volume(&script, 100.0);
        app.tick_with_clock(now, Some(time.clone()));
        now += 16;
        assert_ne!(app.clock.readout.as_deref(), Some("0"));
        for _ in 0..120 {
            app.tick_with_clock(now, Some(time.clone()));
            now += 16;
        }
        assert_eq!(app.clock.readout.as_deref(), Some("100"));
        assert_eq!(painted_lines(&app), vec!["100"]);

        // The hold expires and the text cross-fades back to the clock time.
        let hold_end = now + app.typed_config.appearance.clock.transient_hold_ms as u64 + 32;
        app.tick_with_clock(hold_end, Some(time.clone()));
        let layers = app.clock.text_layers.as_ref().expect("time cross-fade");
        assert_eq!(
            layers.len(),
            2,
            "readout -> time text cross-fade in {mode:?}"
        );
        assert_eq!(layers[1].lines, vec!["10", "30"]);
        let settled = hold_end + app.typed_config.timing.fade_anim as u64 + 16;
        app.tick_with_clock(settled, Some(time.clone()));
        assert_eq!(painted_lines(&app), vec!["10", "30"]);
        assert_eq!(app.clock.text_layers.as_ref().unwrap().len(), 1);
        assert!(app.clock.readout.is_none());

        // Rapid brightness steps update the same way, including the 0 and 100 edges.
        let mut now = settled + 100;
        for screen in [60.0, 25.0, 0.0] {
            push_brightness(&script, screen);
            app.tick_with_clock(now, Some(time.clone()));
            assert_eq!(
                app.clock_lanes.transient.as_ref().map(|t| t.source),
                Some(ReadoutSource::Brightness)
            );
            let readout = app.clock.readout.clone().expect("brightness readout");
            let layers = app.clock.text_layers.as_ref().unwrap();
            assert!(
                layers
                    .iter()
                    .any(|layer| layer.lines == vec![readout.clone()]),
                "brightness readout {readout} painted in {mode:?}"
            );
            now += 16;
        }
        for _ in 0..120 {
            app.tick_with_clock(now, Some(time.clone()));
            now += 16;
        }
        assert_eq!(app.clock.readout.as_deref(), Some("0"));
        assert_eq!(painted_lines(&app), vec!["0"]);
        push_brightness(&script, 100.0);
        app.tick_with_clock(now, Some(time.clone()));
        now += 16;
        for _ in 0..120 {
            app.tick_with_clock(now, Some(time.clone()));
            now += 16;
        }
        assert_eq!(app.clock.readout.as_deref(), Some("100"));
        assert_eq!(painted_lines(&app), vec!["100"]);

        let hold_end = now + app.typed_config.appearance.clock.transient_hold_ms as u64 + 32;
        app.tick_with_clock(hold_end, Some(time.clone()));
        let settled = hold_end + app.typed_config.timing.fade_anim as u64 + 16;
        app.tick_with_clock(settled, Some(time.clone()));
        assert!(app.clock.readout.is_none());
        assert_eq!(painted_lines(&app), vec!["10", "30"]);
    }
}

#[test]
fn capture_notices_honor_notify_and_wire_annotate_preview_actions() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    struct CaptureDomain {
        still_ok: Arc<AtomicBool>,
    }
    impl tinshell_applets::domains::Domain for CaptureDomain {
        fn name(&self) -> &'static str {
            "screengrab"
        }
        fn members(&self) -> &'static [&'static str] {
            &[
                "resolveGeometry",
                "takeStill",
                "startRecording",
                "stopRecording",
            ]
        }
        fn call(
            &mut self,
            member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            match member {
                "resolveGeometry" => Ok(serde_json::json!("0,0 10x10")),
                "takeStill" => Ok(serde_json::json!(self.still_ok.load(Ordering::SeqCst))),
                "startRecording" | "stopRecording" => Ok(serde_json::Value::Null),
                _ => Ok(serde_json::Value::Null),
            }
        }
    }
    struct NamingDomain;
    impl tinshell_applets::domains::Domain for NamingDomain {
        fn name(&self) -> &'static str {
            "screengrab-naming"
        }
        fn members(&self) -> &'static [&'static str] {
            &["renderCapturePath"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[serde_json::Value],
        ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
            Ok(serde_json::json!("/tmp/tinshell-notice-capture.png"))
        }
    }
    let still_ok = Arc::new(AtomicBool::new(true));
    let mut app = app("capture-notice");
    let fake = install_fake(&mut app);
    fake.with_stdout("capture-notify", b"annotate\n");
    app.notify_command = std::path::PathBuf::from("capture-notify");
    app.route_command = std::path::PathBuf::from("capture-route");
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(CaptureDomain {
        still_ok: still_ok.clone(),
    }));
    backend.register_domain(Box::new(NamingDomain));
    app.backend = backend;
    assert!(matches!(
        app.run_capture("fullscreen", false, 0.0, false),
        CaptureOutcome::Pending { .. }
    ));
    app.tick(80);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !fake
        .calls()
        .iter()
        .any(|call| call.program == "capture-route")
    {
        assert!(std::time::Instant::now() < deadline, "action route ran");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let calls = fake.calls();
    let notice = calls
        .iter()
        .find(|call| call.program == "capture-notify")
        .expect("notify call");
    let notice = notice.args.join(" ");
    assert!(notice.contains("Screenshot saved"), "{notice}");
    assert!(notice.contains("--action=annotate=Annotate"), "{notice}");
    assert!(notice.contains("--action=preview=Preview"), "{notice}");
    assert!(
        notice.contains("/tmp/tinshell-notice-capture.png"),
        "{notice}"
    );
    let routed = calls
        .iter()
        .find(|call| call.program == "capture-route")
        .expect("route call");
    assert_eq!(
        routed.args,
        vec!["annotate", "open", "/tmp/tinshell-notice-capture.png"]
    );

    still_ok.store(false, Ordering::SeqCst);
    let before_notices = fake
        .calls()
        .iter()
        .filter(|call| call.program == "capture-notify")
        .count();
    assert!(matches!(
        app.run_capture("fullscreen", false, 100.0, false),
        CaptureOutcome::Pending { .. }
    ));
    app.tick(180);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let failed = fake
            .calls()
            .into_iter()
            .filter(|call| call.program == "capture-notify")
            .skip(before_notices)
            .map(|call| call.args.join(" "))
            .collect::<Vec<_>>();
        if failed.iter().any(|line| line.contains("Screenshot failed")) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "failure notice ran: {failed:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    app.config
        .set_live("screengrab.notify", serde_json::json!(false));
    app.sync_config();
    let before_silent = fake.calls().len();
    assert!(matches!(
        app.run_capture("fullscreen", true, 300.0, false),
        CaptureOutcome::Pending { video: true, .. }
    ));
    app.tick(380);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(
        fake.calls().len(),
        before_silent,
        "notify=false suppresses capture notices"
    );
}

struct ScriptDomain {
    name: &'static str,
    members: &'static [&'static str],
    values: std::sync::Arc<std::sync::Mutex<BTreeMap<String, Value>>>,
    calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    events: std::sync::Arc<std::sync::Mutex<Vec<tinshell_applets::domains::DomainEvent>>>,
}

impl tinshell_applets::domains::Domain for ScriptDomain {
    fn name(&self) -> &'static str {
        self.name
    }
    fn members(&self) -> &'static [&'static str] {
        self.members
    }
    fn call(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        self.calls.lock().unwrap().push((
            member.to_string(),
            args.first().cloned().unwrap_or(Value::Null),
        ));
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(member)
            .cloned()
            .unwrap_or(Value::Null))
    }
    fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

struct ScriptBackend {
    values: std::sync::Arc<std::sync::Mutex<BTreeMap<String, Value>>>,
    calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    events: BTreeMap<
        &'static str,
        std::sync::Arc<std::sync::Mutex<Vec<tinshell_applets::domains::DomainEvent>>>,
    >,
}

impl ScriptBackend {
    fn new() -> Self {
        Self {
            values: std::sync::Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            events: BTreeMap::new(),
        }
    }
    fn set(&self, member: &str, value: Value) {
        self.values
            .lock()
            .unwrap()
            .insert(member.to_string(), value);
    }
    fn calls_for(&self, member: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(called, _)| called == member)
            .count()
    }
    fn push(&self, domain: &'static str, member: &str, value: Value) {
        self.events
            .get(domain)
            .unwrap()
            .lock()
            .unwrap()
            .push(tinshell_applets::domains::DomainEvent::new(member, value));
    }
    fn backend(&mut self, domains: &[(&'static str, &'static [&'static str])]) -> Backend {
        let mut backend = Backend::empty();
        for (name, members) in domains {
            let events = self.events.entry(name).or_default().clone();
            backend.register_domain(Box::new(ScriptDomain {
                name,
                members,
                values: self.values.clone(),
                calls: self.calls.clone(),
                events,
            }));
        }
        backend
    }
}

fn hold_all_poll_deadlines(app: &mut DockApp, deadline: u64) {
    app.schedule_all_polls(0);
    for value in app.backend_poll_deadlines.values_mut() {
        *value = deadline;
    }
    for key in ["wifiMenu", "bluetoothMenu"] {
        app.backend_poll_deadlines.insert(key.to_string(), deadline);
    }
}

#[test]
fn wifi_menu_snapshot_and_events_apply_before_poll_deadline() {
    let mut script = ScriptBackend::new();
    script.set(
        "wifiSnapshot",
        serde_json::json!({
            "status": {"enabled": true, "connected": false, "signal": 50, "connectivity": "full"},
            "networks": [{"ssid": "Cached", "signal": 40, "security": "wpa", "inUse": false}],
            "saved": ["Cached"],
            "scanning": true,
            "pendingAction": null
        }),
    );
    script.set("scanWifiNetworks", serde_json::json!([]));
    script.set("savedSsidList", serde_json::json!(["Cached"]));
    script.set("netState", serde_json::json!({"downRing": 10, "upRing": 5}));
    let mut app = app("wifi-events");
    app.backend = script.backend(&[
        (
            "wifi",
            &[
                "wifiSnapshot",
                "scanWifiNetworks",
                "savedSsidList",
                "wifiStatus",
            ],
        ),
        ("network", &["netState"]),
    ]);
    hold_all_poll_deadlines(&mut app, 30_000);
    app.menus.open = Some(MenuKind::Wifi);
    app.models.refresh_wifi_menu(&mut app.backend);
    assert!(app.models.wifi.enabled);
    assert_eq!(app.models.wifi.networks.len(), 1);
    assert_eq!(app.models.wifi.networks[0].ssid, "Cached");
    assert_eq!(app.models.wifi.saved, vec!["Cached".to_string()]);
    assert!(app.models.wifi.scanning);

    script.push(
        "wifi",
        "scanWifiNetworks",
        serde_json::json!([
            {"ssid": "Fresh", "signal": 70, "security": "", "inUse": false}
        ]),
    );
    script.push("wifi", "savedSsidList", serde_json::json!(["Fresh"]));
    app.tick(1_000);
    assert_eq!(app.models.wifi.networks[0].ssid, "Fresh");
    assert_eq!(app.models.wifi.saved, vec!["Fresh".to_string()]);
    assert!(!app.models.wifi.scanning);
    assert!(app.models.wifi.scanned);

    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": false, "connected": false, "signal": 0, "connectivity": "none"}),
    );
    app.tick(2_000);
    assert!(app.models.wifi.networks.is_empty());
    assert!(app.models.wifi.saved.is_empty());
    assert!(!app.models.wifi.scanned);
    let rows = app.live_menu_model().unwrap().rows;
    assert!(rows.iter().any(|row| matches!(
        &row.kind,
        crate::menu::RowKind::Info { text, .. } if text == "WiFi is off"
    )));
    let scans_before = script.calls_for("scanWifiNetworks");
    script.set(
        "wifiSnapshot",
        serde_json::json!({
            "status": {"enabled": false, "connected": false, "signal": 0, "connectivity": "none"},
            "networks": [],
            "saved": [],
            "scanning": false,
            "pendingAction": null
        }),
    );
    app.models.refresh_wifi_menu(&mut app.backend);
    assert_eq!(script.calls_for("scanWifiNetworks"), scans_before);
}

#[test]
fn wifi_pending_actions_resolve_from_action_result_events() {
    let mut script = ScriptBackend::new();
    script.set(
        "wifiStatus",
        serde_json::json!({"enabled": true, "connected": false, "signal": 60, "connectivity": "full"}),
    );
    script.set(
        "connectWifi",
        serde_json::json!({"ok": true, "pending": true, "action": "connectWifi"}),
    );
    script.set(
        "disconnectWifi",
        serde_json::json!({"ok": true, "pending": true, "action": "disconnectWifi"}),
    );
    script.set("netState", serde_json::json!({"downRing": 0, "upRing": 0}));
    let mut app = app("wifi-pending");
    app.backend = script.backend(&[
        (
            "wifi",
            &[
                "wifiStatus",
                "connectWifi",
                "disconnectWifi",
                "wifiSnapshot",
                "scanWifiNetworks",
                "savedSsidList",
            ],
        ),
        ("network", &["netState"]),
    ]);
    hold_all_poll_deadlines(&mut app, 30_000);
    app.models.wifi.enabled = true;
    app.apply_menu_action(
        crate::menu::MenuAction::WifiClick {
            ssid: "Cafe".to_string(),
            security: "wpa".to_string(),
        },
        100,
    );
    assert_eq!(app.models.wifi.connecting.as_deref(), Some("Cafe"));
    assert_eq!(app.models.wifi.pending_action.as_deref(), Some("connect"));
    script.push(
        "wifi",
        "wifiActionResult",
        serde_json::json!({"ok": false, "error": "needs password", "action": "connect"}),
    );
    app.tick(1_000);
    assert!(app.models.wifi.connecting.is_none());
    assert!(app.models.wifi.pending_action.is_none());
    assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe"));

    script.push(
        "wifi",
        "wifiStatus",
        serde_json::json!({"enabled": true, "connected": true, "signal": 80, "connectivity": "full"}),
    );
    app.tick(1_500);
    app.apply_menu_action(crate::menu::MenuAction::WifiDisconnect, 2_000);
    assert_eq!(
        app.models.wifi.pending_action.as_deref(),
        Some("disconnect")
    );
    script.push(
        "wifi",
        "wifiActionResult",
        serde_json::json!({"ok": false, "error": "busy", "action": "disconnect"}),
    );
    app.tick(3_000);
    assert!(app.models.wifi.connecting.is_none());
    assert!(app.models.wifi.pending_action.is_none());
    assert_eq!(app.models.wifi.menu_error.as_deref(), Some("busy"));
}

#[test]
fn bluetooth_events_and_pending_actions_apply_before_poll_deadline() {
    let mut script = ScriptBackend::new();
    script.set(
        "bluetoothStatus",
        serde_json::json!({"enabled": true, "connected": false}),
    );
    script.set("adapterExists", serde_json::json!(true));
    script.set("adapterDiscovering", serde_json::json!(false));
    script.set("isBluetoothEnabled", serde_json::json!(true));
    script.set("bluetoothEnabledStore.get", serde_json::json!(true));
    script.set("listBluetoothDevices", serde_json::json!([]));
    script.set(
        "connectDevice",
        serde_json::json!({"ok": true, "pending": true, "action": "connectDevice"}),
    );
    script.set(
        "pairDevice",
        serde_json::json!({"ok": true, "pending": true, "action": "pairDevice"}),
    );
    script.set(
        "removeDevice",
        serde_json::json!({"ok": true, "pending": true, "action": "removeDevice"}),
    );
    let mut app = app("bt-events");
    app.backend = script.backend(&[(
        "bluetooth",
        &[
            "bluetoothStatus",
            "adapterExists",
            "adapterDiscovering",
            "isBluetoothEnabled",
            "bluetoothEnabledStore.get",
            "setBluetoothEnabled",
            "listBluetoothDevices",
            "connectDevice",
            "pairDevice",
            "removeDevice",
            "registerAgent",
            "unregisterAgent",
            "startDiscovery",
            "stopDiscovery",
        ],
    )]);
    hold_all_poll_deadlines(&mut app, 30_000);
    app.models.bluetooth.enabled = true;
    app.models.bluetooth.restore_settled = true;
    script.push(
        "bluetooth",
        "listBluetoothDevices",
        serde_json::json!([
            {"path": "/dev/1", "name": "Headset", "icon": "audio", "connected": false, "paired": true, "trusted": false},
            {"path": "/dev/2", "name": "Speaker", "icon": "audio", "connected": false, "paired": false, "trusted": false}
        ]),
    );
    script.push("bluetooth", "adapterDiscovering", serde_json::json!(true));
    app.tick(500);
    assert_eq!(app.models.bluetooth.devices.len(), 2);
    assert!(app.models.bluetooth.discovering);

    app.apply_menu_action(
        crate::menu::MenuAction::BtClick {
            path: "/dev/1".to_string(),
            connected: false,
            paired: true,
        },
        600,
    );
    assert_eq!(app.models.bluetooth.busy_path.as_deref(), Some("/dev/1"));
    assert_eq!(
        app.models.bluetooth.pending_action.as_deref(),
        Some("connectDevice")
    );
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "connectDevice"}),
    );
    app.tick(1_000);
    assert!(app.models.bluetooth.busy_path.is_none());
    assert!(app.models.bluetooth.pending_action.is_none());

    app.apply_menu_action(
        crate::menu::MenuAction::BtClick {
            path: "/dev/2".to_string(),
            connected: false,
            paired: false,
        },
        1_100,
    );
    assert_eq!(
        app.models.bluetooth.pending_action.as_deref(),
        Some("pairDevice")
    );
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "pairDevice"}),
    );
    app.tick(1_500);
    assert!(script.calls_for("connectDevice") >= 2);
    assert_eq!(
        app.models.bluetooth.pending_action.as_deref(),
        Some("connectDevice")
    );
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "connectDevice"}),
    );
    app.tick(2_000);
    assert!(app.models.bluetooth.busy_path.is_none());
    assert!(app.models.bluetooth.pending_action.is_none());

    app.apply_menu_action(
        crate::menu::MenuAction::BtForget {
            path: "/dev/1".to_string(),
        },
        2_100,
    );
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": false, "error": "remove denied", "action": "removeDevice"}),
    );
    app.tick(2_500);
    assert!(app.models.bluetooth.pending_action.is_none());
    assert_eq!(
        app.models.bluetooth.menu_error.as_deref(),
        Some("remove denied")
    );

    app.models.bluetooth.enabled = true;
    app.menus.open = Some(MenuKind::Bluetooth);
    app.prepare_menu(MenuKind::Bluetooth, 2_600);
    assert!(script.calls_for("registerAgent") >= 1);
    assert!(script.calls_for("startDiscovery") >= 1);
    app.close_menu(2_700);
    assert!(script.calls_for("unregisterAgent") >= 1);
    assert!(script.calls_for("stopDiscovery") >= 1);

    script.push("bluetooth", "adapterExists", serde_json::json!(false));
    app.tick(3_000);
    assert_eq!(app.models.bluetooth.adapter_exists, Some(false));
    assert!(!app.models.bluetooth.enabled);
    assert!(app.models.bluetooth.devices.is_empty());
    assert!(app.models.bluetooth.hidden);

    app.models.bluetooth.enabled = false;
    app.models.bluetooth.restore_settled = false;
    script.push("bluetooth", "adapterExists", serde_json::json!(true));
    app.tick(3_500);
    assert_eq!(app.models.bluetooth.adapter_exists, Some(true));
    assert!(app.models.bluetooth.restore_settled);
    assert!(script.calls_for("setBluetoothEnabled") >= 1);
}

#[test]
fn bluetooth_toggle_keeps_pending_state_and_ignores_stale_status() {
    let mut script = ScriptBackend::new();
    script.set(
        "bluetoothStatus",
        serde_json::json!({"enabled": false, "connected": false}),
    );
    script.set("adapterExists", serde_json::json!(true));
    script.set("adapterDiscovering", serde_json::json!(false));
    script.set("isBluetoothEnabled", serde_json::json!(false));
    script.set("bluetoothEnabledStore.get", serde_json::json!(false));
    script.set("listBluetoothDevices", serde_json::json!([]));
    script.set(
        "setBluetoothEnabled",
        serde_json::json!({"ok": true, "pending": true, "action": "setEnabled"}),
    );
    let mut app = app("bt-toggle-bounce");
    app.backend = script.backend(&[(
        "bluetooth",
        &[
            "bluetoothStatus",
            "adapterExists",
            "adapterDiscovering",
            "isBluetoothEnabled",
            "bluetoothEnabledStore.get",
            "bluetoothEnabledStore.set",
            "setBluetoothEnabled",
            "listBluetoothDevices",
        ],
    )]);
    hold_all_poll_deadlines(&mut app, 30_000);
    app.models.bluetooth.enabled = false;
    app.models.bluetooth.hidden = true;
    app.models.bluetooth.restore_settled = true;

    // Off -> on: the immediate stale poll must not snap the applet back.
    app.run_step_action("bluetooth", 1, 100);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
    assert!(app.models.bluetooth.enabled);
    assert!(!app.models.bluetooth.hidden);
    assert_eq!(app.models.bluetooth.step.target, 1.0);

    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": false, "connected": false}),
    );
    app.tick(200);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
    assert!(app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.step.target, 1.0);
    let config = app.typed_config.clone();
    app.models
        .refresh_group(&mut app.backend, &config, "bluetooth", 250, None, None);
    assert!(app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));

    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "setEnabled", "enabled": true}),
    );
    app.tick(300);
    assert!(app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": false, "connected": false}),
    );
    app.tick(350);
    assert!(app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": true, "connected": false}),
    );
    app.tick(400);
    assert!(app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.pending_toggle, None);
    assert_eq!(app.models.bluetooth.pending_toggle_previous, None);

    // On -> off: stale true values must not snap the applet back either.
    script.set(
        "bluetoothStatus",
        serde_json::json!({"enabled": true, "connected": false}),
    );
    app.run_step_action("bluetooth", 0, 500);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
    assert!(!app.models.bluetooth.enabled);
    assert!(app.models.bluetooth.hidden);
    assert_eq!(app.models.bluetooth.step.target, 0.0);
    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": true, "connected": false}),
    );
    app.tick(550);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
    assert!(!app.models.bluetooth.enabled);
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "setEnabled", "enabled": false}),
    );
    app.tick(600);
    assert!(!app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": false, "connected": false}),
    );
    app.tick(650);
    assert!(!app.models.bluetooth.enabled);
    assert_eq!(app.models.bluetooth.pending_toggle, None);
    script.set(
        "bluetoothStatus",
        serde_json::json!({"enabled": false, "connected": false}),
    );

    // Rapid repeat clicks keep the latest desired state and ignore the
    // earlier mutation result and status events.
    let before_repeat = script.calls_for("setBluetoothEnabled");
    app.run_step_action("bluetooth", 1, 700);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
    assert!(app.models.bluetooth.enabled);
    app.run_step_action("bluetooth", 0, 710);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
    assert!(!app.models.bluetooth.enabled);
    assert!(script.calls_for("setBluetoothEnabled") >= before_repeat + 2);
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "setEnabled", "enabled": true}),
    );
    app.tick(750);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
    assert!(!app.models.bluetooth.enabled);
    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": true, "connected": false}),
    );
    app.tick(800);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
    assert!(!app.models.bluetooth.enabled);
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": true, "action": "setEnabled", "enabled": false}),
    );
    app.tick(850);
    script.push(
        "bluetooth",
        "bluetoothStatus",
        serde_json::json!({"enabled": false, "connected": false}),
    );
    app.tick(900);
    assert_eq!(app.models.bluetooth.pending_toggle, None);
    assert!(!app.models.bluetooth.enabled);

    // A failed mutation rolls back to the real backend state and keeps
    // the existing error text.
    app.run_step_action("bluetooth", 1, 1000);
    assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
    assert!(app.models.bluetooth.enabled);
    script.push(
        "bluetooth",
        "bluetoothActionResult",
        serde_json::json!({"ok": false, "error": "adapter busy", "action": "setEnabled", "enabled": true}),
    );
    app.tick(1050);
    assert_eq!(app.models.bluetooth.pending_toggle, None);
    assert!(!app.models.bluetooth.enabled);
    assert!(app.models.bluetooth.hidden);
    assert_eq!(
        app.models.bluetooth.menu_error.as_deref(),
        Some("adapter busy")
    );
}

#[test]
fn battery_store_events_refresh_cap_before_poll_deadline() {
    let mut script = ScriptBackend::new();
    script.set(
        "batteryState",
        serde_json::json!({"percentage": 80.0, "wattage": -4.0, "status": "Discharging"}),
    );
    script.set("chargeThresholdStore.get", serde_json::json!(80));
    script.set("pluggedSinceStore.get", serde_json::json!(0));
    script.set("readFileAsync", serde_json::json!("80"));
    let mut app = app("battery-events");
    app.backend = script.backend(&[
        (
            "battery",
            &[
                "batteryState",
                "chargeThresholdStore.get",
                "pluggedSinceStore.get",
                "pluggedSinceStore.set",
            ],
        ),
        ("fs", &["readFileAsync", "writeFileAsync"]),
    ]);
    hold_all_poll_deadlines(&mut app, 30_000);
    script.set("chargeThresholdStore.get", serde_json::json!(70));
    script.set("readFileAsync", serde_json::json!("70"));
    script.push(
        "battery",
        "chargeThresholdStore.changed",
        serde_json::json!({"key": "chargeThreshold", "value": 70}),
    );
    let state_before = script.calls_for("batteryState");
    app.tick(1_000);
    assert!(script.calls_for("batteryState") > state_before);
    assert_eq!(app.models.battery.cap, Some(70.0));
    assert!(app.models.battery.cap_verified);

    script.set("pluggedSinceStore.get", serde_json::json!(1_234_567));
    script.push(
        "battery",
        "pluggedSinceStore.changed",
        serde_json::json!({"key": "pluggedSince", "value": 1_234_567}),
    );
    let state_before = script.calls_for("batteryState");
    app.tick(2_000);
    assert!(script.calls_for("batteryState") > state_before);
}

#[test]
fn volume_brightness_mpris_tablet_and_workspace_events_skip_backend_polls() {
    let mut script = ScriptBackend::new();
    let mut app = app("readout-events");
    app.backend = script.backend(&[
        ("volume", &["volumeState", "setVolume"]),
        ("brightness", &["brightnessState", "setScreenBrightness"]),
        ("mpris", &["mprisState"]),
        ("tablet", &["onTabletChange"]),
        ("workspaces", &["onWorkspaceEvents"]),
    ]);
    hold_all_poll_deadlines(&mut app, 30_000);
    script.push(
        "volume",
        "volumeState",
        serde_json::json!({"available": true, "volume": 65, "muted": false, "kind": "speaker"}),
    );
    script.push(
        "brightness",
        "brightnessState",
        serde_json::json!({"screen": 42.0}),
    );
    script.push(
        "mpris",
        "mprisState",
        serde_json::json!({"event": [{
            "noPlayer": false,
            "playing": true,
            "player": "spotify",
            "title": "Track",
            "artist": "Artist",
            "positionUs": 0,
            "lengthUs": 1_000_000,
            "sampledAtUs": 0
        }]}),
    );
    script.push(
        "tablet",
        "onTabletChange",
        serde_json::json!({"event": [true]}),
    );
    script.push(
        "workspaces",
        "onWorkspaceEvents",
        serde_json::json!({"event": [7]}),
    );
    app.tick(1_000);
    assert_eq!(
        app.live.applet("volume").map(|applet| applet.reading),
        Some(65.0)
    );
    assert_eq!(
        app.live.applet("brightness").map(|applet| applet.reading),
        Some(42.0)
    );
    assert_eq!(app.models.media.title, "Track");
    assert!(app.models.media.playing);
    assert!(app.models.tablet);
    assert_eq!(app.models.workspaces.active, 7);
    assert!(script.calls.lock().unwrap().is_empty());
}

#[test]
fn screengrab_recording_event_and_start_failure_notice_apply_before_poll() {
    let mut script = ScriptBackend::new();
    script.set("resolveGeometry", serde_json::json!("0,0 10x10"));
    script.set(
        "renderCapturePath",
        serde_json::json!("/tmp/tinshell-fail.mp4"),
    );
    script.set("startRecording", serde_json::json!(false));
    script.set("isRecording", serde_json::json!(false));
    let mut app = app("capture-events");
    let fake = install_fake(&mut app);
    app.notify_command = std::path::PathBuf::from("capture-notify");
    app.config
        .set_live("screengrab.showDock", serde_json::json!(false));
    app.sync_config();
    app.backend = script.backend(&[
        (
            "screengrab",
            &[
                "resolveGeometry",
                "startRecording",
                "isRecording",
                "syncShowDock",
            ],
        ),
        ("screengrab-naming", &["renderCapturePath"]),
    ]);
    hold_all_poll_deadlines(&mut app, 30_000);
    assert!(matches!(
        app.run_capture("fullscreen", true, 0.0, false),
        CaptureOutcome::Pending { video: true, .. }
    ));
    app.tick(80);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let logged = fake
            .calls()
            .into_iter()
            .filter(|call| call.program == "capture-notify")
            .map(|call| call.args.join(" "))
            .collect::<Vec<_>>();
        if logged.iter().any(|line| line.contains("Recording failed")) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "failure notice ran: {logged:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.models.screengrab.recording);
    assert!(!app.capture_active);
    assert!(app.row.is_dock_visible());

    script.set("isRecording", serde_json::json!(true));
    script.push(
        "screengrab",
        "recordingState",
        serde_json::json!({"recording": true, "startUs": 12345}),
    );
    app.tick(1_000);
    assert!(app.models.screengrab.recording);
    assert!(app.models.screengrab.start_ms.is_some());
    assert!(!app.models.screengrab.hidden);
    assert!(app.models.screengrab.attention);

    script.push(
        "screengrab",
        "recordingState",
        serde_json::json!({"recording": false, "startUs": null}),
    );
    app.tick(2_000);
    assert!(!app.models.screengrab.recording);
    assert!(app.models.screengrab.start_ms.is_none());
    assert!(app.models.screengrab.hidden);

    script.calls.lock().unwrap().clear();
    app.config
        .set_live("screengrab.showDock", serde_json::json!(true));
    app.sync_config();
    assert!(
        script
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(member, arg)| { member == "syncShowDock" && arg == &serde_json::json!(true) })
    );
}
