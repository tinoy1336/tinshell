use super::*;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use tinshell_app::AppIdentity;
use tinshell_ipc::{Call, Reply, Request};
use tinshell_paths::{MapEnv, Paths};
use tinshell_services::greetd::{GreetdError, Request as GreetdRequest, Response};
use tinshell_services::pam::{PamOutcome, PamReport};
use tinshell_window::WindowKind;

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn env() -> AppEnv {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("tinshell-greeter-app-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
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
        identity: AppIdentity::development("greeter", "greeter"),
        paths,
    }
}

fn session() -> SessionEntry {
    SessionEntry::new(
        "hyprland.desktop",
        "Hyprland",
        vec!["Hyprland".into()],
        "Hyprland",
        crate::sessions::SessionType::Wayland,
    )
}

struct FakeTransport {
    responses: Vec<Response>,
    requests: Vec<GreetdRequest>,
}

impl GreeterTransport for FakeTransport {
    fn request(&mut self, request: &GreetdRequest) -> Result<Response, GreetdError> {
        self.requests.push(request.clone());
        if self.responses.is_empty() {
            return Err(GreetdError::MissingSocket);
        }
        Ok(self.responses.remove(0))
    }
}

struct FakeBatteryDomain {
    percentage: f64,
    stored: Option<f64>,
}

impl tinshell_applets::domains::Domain for FakeBatteryDomain {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "batteryState",
            "chargeThresholdStore.reload",
            "chargeThresholdStore.get",
        ]
    }

    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "batteryState" => Ok(json!({
                "percentage": self.percentage,
                "status": "Discharging",
                "wattage": null
            })),
            "chargeThresholdStore.reload" => Ok(Value::Null),
            "chargeThresholdStore.get" => Ok(self.stored.map(Value::from).unwrap_or(Value::Null)),
            other => Err(tinshell_ipc::applets::AppletError {
                kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                message: format!("unexpected battery member {other}"),
            }),
        }
    }
}

struct FakeFsDomain {
    threshold: Option<String>,
}

impl tinshell_applets::domains::Domain for FakeFsDomain {
    fn name(&self) -> &'static str {
        "fs"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "readFileAsync",
            "writeFileAsync",
            "readUserFileAsync",
            "writeUserFileAsync",
        ]
    }

    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "readFileAsync" => Ok(Value::String(self.threshold.clone().unwrap_or_default())),
            "writeFileAsync" | "writeUserFileAsync" => Ok(Value::Bool(false)),
            "readUserFileAsync" => Ok(json!({"ok": false, "contents": ""})),
            other => Err(tinshell_ipc::applets::AppletError {
                kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                message: format!("unexpected fs member {other}"),
            }),
        }
    }
}

struct FakeVolumeDomain;

impl tinshell_applets::domains::Domain for FakeVolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn members(&self) -> &'static [&'static str] {
        &["volumeState", "sinkReady"]
    }

    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "volumeState" => {
                Ok(json!({"available": false, "volume": 0, "muted": false, "kind": "speaker"}))
            }
            "sinkReady" => Ok(Value::Bool(false)),
            other => Err(tinshell_ipc::applets::AppletError {
                kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                message: format!("unexpected volume member {other}"),
            }),
        }
    }
}

fn isolate_strip_paths(app: &mut GreeterApp, dir: &std::path::Path) {
    let capacity = dir.join("capacity");
    std::fs::write(&capacity, "46\n").unwrap();
    app.strip_paths.battery_capacity = capacity;
    app.strip_paths.battery_charge_threshold = dir.join("charge_control_end_threshold");
    app.strip_paths.backlight_dir = dir.join("backlight");
    app.strip_paths.proc_stat = dir.join("stat");
    app.strip_paths.proc_meminfo = dir.join("meminfo");
}

fn open_battery_sample(state: &crate::strip::StripState) -> tinshell_dock::render::BatterySample {
    state
        .render_cells()
        .into_iter()
        .find(|cell| cell.name == "battery")
        .and_then(|cell| match cell.visual {
            Some(tinshell_dock::render::LiveVisual::Battery(sample)) => Some(sample),
            _ => None,
        })
        .expect("open battery sample")
}

struct FakeAuth {
    report: PamReport,
}

impl Authenticator for FakeAuth {
    fn authenticate(&mut self, _username: &str, _password: &str) -> PamReport {
        self.report.clone()
    }
}

#[test]
fn greeter_registers_ping_and_build_report() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let stamp_path = environment
        .paths
        .cache_home
        .join("tinshell-v2/build-stamp.json");
    std::fs::create_dir_all(stamp_path.parent().unwrap()).unwrap();
    std::fs::write(&stamp_path, r#"{"fingerprint": "abc123"}"#).unwrap();
    let mut app = GreeterApp::mount(environment, RunMode::PreviewLogin, &[]).unwrap();
    let registry = app.register_commands();
    assert!(registry.has_route("greeter", &["ping"]));
    assert!(registry.has_route("greeter", &["debug", "build"]));
    assert!(registry.has_route("greeter", &["status"]));
    assert!(registry.has_route("greeter", &["quit"]));
    assert_eq!(
        registry.invoke(&mut app, &["greeter".into(), "ping".into()]),
        Reply::text("pong")
    );
    let build = registry.invoke(
        &mut app,
        &["greeter".into(), "debug".into(), "build".into()],
    );
    let Reply::Text { text } = build else {
        panic!("expected build text reply");
    };
    assert!(text.starts_with("product: preview\n"));
    assert!(text.contains("\nartifact: "));
    assert!(text.contains("\nstamp: abc123\n"));
    assert!(text.contains(&format!("\nstampPath: {}", stamp_path.display())));
    let status = registry.invoke(&mut app, &["greeter".into(), "status".into()]);
    match status {
        Reply::Json { value } => {
            assert_eq!(value["product"], "preview");
            assert_eq!(value["preview"], true);
            assert!(value.get("password").is_none());
        }
        other => panic!("expected status JSON, got {other:?}"),
    }
    assert_eq!(
        registry.invoke(&mut app, &["greeter".into(), "quit".into()]),
        Reply::text("quitting")
    );
    assert!(app.quit_requested);
    assert!(GreeterApp::mount(env(), RunMode::Login, &["extra".into()]).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn service_dispatches_greeter_routes_and_quit_call() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    let mut service = app.service().unwrap();
    let ping = Request::new(
        1,
        Call::Invoke {
            argv: vec!["greeter".into(), "ping".into()],
        },
    );
    let (response, quit) = service.handle_request(&ping);
    assert!(!quit);
    assert_eq!(response.reply, Reply::text("pong"));
    let quit_request = Request::new(2, Call::Quit);
    let (response, should_quit) = service.handle_request(&quit_request);
    assert!(should_quit);
    assert_eq!(response.reply, Reply::text("ok"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preview_submit_reports_without_starting_a_session_or_writing_last_user() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let greeter_dir = environment.paths.greeter_dir.clone();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.card.user.set_text("alice");
    let message = app.submit_preview().unwrap();
    assert_eq!(message, "Preview: would start Hyprland as alice");
    assert!(!app.card.busy);
    assert!(!greeter_dir.join("last-user").exists());
    assert!(!app.take_handoff_request());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn output_events_add_lock_surfaces_and_each_window_renders_its_size() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    for id in [1u32, 2] {
        let event = OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(id),
                ..Default::default()
            },
            change: OutputChange::Added,
        };
        app.output_event(&event);
    }
    assert_eq!(app.window_specs().len(), 2);
    let first = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
    assert_eq!((first.width(), first.height()), (800, 600));
    let second = app.render_window("greeter-1", 1024, 768, 1.0).unwrap();
    assert_eq!((second.width(), second.height()), (1024, 768));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn output_hotplug_removes_and_adds_lock_bindings_with_stable_keys() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    for id in [1u32, 2] {
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(id),
                ..Default::default()
            },
            change: OutputChange::Added,
        });
    }
    let keys: Vec<String> = app
        .window_bindings()
        .into_iter()
        .map(|binding| binding.key)
        .collect();
    assert_eq!(keys, vec!["greeter-0", "greeter-1"]);
    app.window_event(
        "greeter-0",
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 800,
            height: 600,
        },
    );
    app.output_event(&OutputEvent {
        output: tinshell_app::OutputInfo {
            id: tinshell_app::OutputId(1),
            ..Default::default()
        },
        change: OutputChange::Removed,
    });
    let keys: Vec<String> = app
        .window_bindings()
        .into_iter()
        .map(|binding| binding.key)
        .collect();
    assert_eq!(keys, vec!["greeter-1"]);
    assert!(!app.window_sizes.contains_key("greeter-0"));
    assert_eq!(app.window_specs().len(), 1);
    app.output_event(&OutputEvent {
        output: tinshell_app::OutputInfo {
            id: tinshell_app::OutputId(3),
            ..Default::default()
        },
        change: OutputChange::Added,
    });
    let keys: Vec<String> = app
        .window_bindings()
        .into_iter()
        .map(|binding| binding.key)
        .collect();
    assert_eq!(keys, vec!["greeter-1", "greeter-2"]);
    let rendered = app.render_window("greeter-2", 1024, 768, 1.0).unwrap();
    assert_eq!((rendered.width(), rendered.height()), (1024, 768));
    let _ = std::fs::remove_dir_all(dir);
}

fn char_key_event(ch: char) -> WindowEvent {
    WindowEvent::Key {
        window: tinshell_app::WindowId(1),
        keycode: 0,
        keysym: Some(ch as u32),
        utf8: Some(ch.to_string()),
        pressed: true,
        modifiers: tinshell_app::KeyModifiers::default(),
    }
}

#[test]
fn lock_cards_keep_independent_password_and_focus_state_per_output() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    for id in [1u32, 2] {
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(id),
                ..Default::default()
            },
            change: OutputChange::Added,
        });
    }
    app.window_event(
        "greeter-0",
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 800,
            height: 600,
        },
    );
    app.window_event(
        "greeter-1",
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(2),
            width: 1024,
            height: 768,
        },
    );
    app.window_event("greeter-0", &char_key_event('a'));
    app.window_event("greeter-1", &char_key_event('b'));
    app.window_event("greeter-1", &char_key_event('c'));
    assert_eq!(app.card_for_window("greeter-0").password.text(), "a");
    assert_eq!(app.card_for_window("greeter-1").password.text(), "bc");
    assert_ne!(
        app.card_for_window("greeter-0").password.text(),
        app.card_for_window("greeter-1").password.text()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_lock_card_render_paints_the_minimal_fallback_surface() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    for id in [1u32, 2] {
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(id),
                ..Default::default()
            },
            change: OutputChange::Added,
        });
    }
    let mut normal = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
    let normal_pixels = normal.data().unwrap().to_vec();
    app.lock_render_failures
        .insert("greeter-1".to_string(), "card broken".to_string());
    let mut fallback = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
    assert_eq!((fallback.width(), fallback.height()), (800, 600));
    let fallback_pixels = fallback.data().unwrap().to_vec();
    assert_ne!(normal_pixels, fallback_pixels);
    let mut again = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
    assert_eq!(fallback_pixels, again.data().unwrap().to_vec());
    let plan = app.lock_surface_plans.get("greeter-1").unwrap();
    assert!(plan.is_minimal());
    assert_eq!(plan.error(), Some("card broken"));
    app.lock_render_failures.remove("greeter-1");
    let mut recovered = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
    assert_eq!(normal_pixels, recovered.data().unwrap().to_vec());
    assert!(!app.lock_surface_plans.contains_key("greeter-1"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lock_render_failure_stays_isolated_to_one_output() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    for id in [1u32, 2] {
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(id),
                ..Default::default()
            },
            change: OutputChange::Added,
        });
    }
    app.window_event("greeter-0", &char_key_event('a'));
    app.window_event("greeter-1", &char_key_event('b'));
    let mut normal0 = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
    let normal0_pixels = normal0.data().unwrap().to_vec();
    let mut normal1 = app.render_window("greeter-1", 1024, 768, 1.0).unwrap();
    let normal1_pixels = normal1.data().unwrap().to_vec();
    app.lock_render_failures
        .insert("greeter-0".to_string(), "card broken".to_string());
    let mut fallback0 = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
    let fallback0_pixels = fallback0.data().unwrap().to_vec();
    assert_eq!((fallback0.width(), fallback0.height()), (800, 600));
    assert_ne!(fallback0_pixels, normal0_pixels);
    assert!(app.lock_surface_plans["greeter-0"].is_minimal());
    let mut still1 = app.render_window("greeter-1", 1024, 768, 1.0).unwrap();
    assert_eq!(still1.data().unwrap().to_vec(), normal1_pixels);
    assert!(!app.lock_surface_plans.contains_key("greeter-1"));
    assert_eq!(app.card_for_window("greeter-0").password.text(), "a");
    assert_eq!(app.card_for_window("greeter-1").password.text(), "b");
    app.lock_render_failures.remove("greeter-0");
    let mut recovered0 = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
    assert_eq!(recovered0.data().unwrap().to_vec(), normal0_pixels);
    assert!(!app.lock_surface_plans.contains_key("greeter-0"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lock_pointer_events_route_to_the_hovered_output_card() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    for id in [1u32, 2] {
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(id),
                ..Default::default()
            },
            change: OutputChange::Added,
        });
    }
    app.window_event(
        "greeter-0",
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 800,
            height: 600,
        },
    );
    app.window_event(
        "greeter-1",
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(2),
            width: 1024,
            height: 768,
        },
    );
    let layout1 = app.card_layout_for_key("greeter-1");
    let eye = layout1.eye;
    app.window_event(
        "greeter-1",
        &WindowEvent::Pointer {
            window: tinshell_app::WindowId(2),
            kind: PointerKind::Motion,
            source: tinshell_app::InputSource::Pointer,
            x: eye.x + eye.width / 2.0,
            y: eye.y + eye.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        },
    );
    assert!(app.card_for_window("greeter-1").hovered.is_some());
    assert!(app.card_for_window("greeter-0").hovered.is_none());
    app.window_event(
        "greeter-1",
        &WindowEvent::Pointer {
            window: tinshell_app::WindowId(2),
            kind: PointerKind::Release(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: eye.x + eye.width / 2.0,
            y: eye.y + eye.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        },
    );
    assert!(app.card_for_window("greeter-1").password_visible());
    assert!(!app.card_for_window("greeter-0").password_visible());
    let layout0 = app.card_layout_for_key("greeter-0");
    let field = layout0.password_field;
    app.window_event(
        "greeter-0",
        &WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::Release(0x110),
            source: tinshell_app::InputSource::Pointer,
            x: field.x + field.width / 2.0,
            y: field.y + field.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        },
    );
    assert_eq!(
        app.card_for_window("greeter-0").focus,
        crate::login::CardFocus::Password
    );
    assert_eq!(
        app.card_for_window("greeter-1").focus,
        crate::login::CardFocus::Password
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lock_close_event_marks_the_lock_failed_and_quits() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    app.window_event("greeter-0", &WindowEvent::Close(tinshell_app::WindowId(1)));
    assert!(app.quit_requested);
    assert!(app.lock.is_failed());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lock_wallpaper_queries_syncs_in_place_and_paints_the_backdrop() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let paths = environment.paths.clone();
    std::fs::create_dir_all(&paths.greeter_dir).unwrap();
    let source = dir.join("current.png");
    std::fs::write(&source, b"new-wallpaper").unwrap();
    let destination = crate::window::greeter_wallpaper_path(&paths);
    std::fs::write(&destination, b"old-longer-wallpaper-bytes").unwrap();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    let source_text = source.to_string_lossy().to_string();
    let queried = app.prepare_lock_wallpaper_with(&mut |argv| {
        assert_eq!(argv, ["awww", "query"]);
        Some(format!("currently displaying: image: {source_text}\n"))
    });
    assert_eq!(queried.as_deref(), Some(source.as_path()));
    assert_eq!(app.wallpaper_path.as_deref(), Some(source.as_path()));
    assert_eq!(std::fs::read(&destination).unwrap(), b"new-wallpaper");
    let none = app.prepare_lock_wallpaper_with(&mut |_| None);
    assert!(none.is_none());
    let preview =
        GreeterApp::mount_with_sessions(env(), RunMode::PreviewLock, &[], vec![]).unwrap();
    assert!(preview.wallpaper_path.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preview_lock_submit_reports_unlock_message_without_pam() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLock, &[], vec![]).unwrap();
    app.card.user.set_text("owner");
    let message = app.submit_preview().unwrap();
    assert_eq!(message, "Preview: unlock (PAM not invoked)");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn login_submit_writes_last_user_and_sets_handoff_on_success() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let last_user_path = environment.paths.greeter_last_user_path();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    app.card.user.set_text("alice");
    app.card.password.set_text("secret");
    let mut transport = FakeTransport {
        responses: vec![
            Response::AuthMessage {
                auth_message_type: tinshell_services::greetd::AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Response::Success,
            Response::Success,
        ],
        requests: Vec::new(),
    };
    let outcome = app.submit_login_with(&mut transport).unwrap();
    assert!(matches!(outcome, LoginOutcome::SessionStarted { .. }));
    assert_eq!(std::fs::read_to_string(&last_user_path).unwrap(), "alice\n");
    assert_eq!(
        app.card.status.as_ref().map(|status| status.text.as_str()),
        Some("Logging in...")
    );
    assert!(app.take_handoff_request());
    assert!(!app.take_handoff_request());
    assert_eq!(app.card.last_user, "alice");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lock_submit_uses_injected_pam_and_defers_quit() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    app.card.user.set_text("owner");
    app.card.password.set_text("wrong");
    let mut auth = FakeAuth {
        report: PamReport {
            outcome: PamOutcome::AuthFailed,
            code: 7,
            message: "Authentication failure".into(),
        },
    };
    let outcome = app.submit_lock_with(&mut auth).unwrap();
    assert!(matches!(outcome, LockAuthOutcome::Failed(_)));
    assert!(app.card.error_state);
    assert!(!app.card.busy);
    app.card.password.set_text("secret");
    let mut ok = FakeAuth {
        report: PamReport {
            outcome: PamOutcome::Success,
            code: 0,
            message: "success".into(),
        },
    };
    let outcome = app.submit_lock_with(&mut ok).unwrap();
    assert_eq!(outcome, LockAuthOutcome::Unlocked);
    assert_eq!(app.unlock_effect(), LockEffect::DeferQuit);
    assert!(app.take_deferred_quit());
    assert!(!app.env.paths.greeter_last_user_path().exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn backend_values_gate_strip_cells_and_keep_power_visible() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    let visible = app.strip.state.visible_names();
    assert!(visible.contains(&"power".to_string()));
    assert!(!visible.contains(&"battery".to_string()));
    app.apply_strip_value(
        "battery",
        "batteryState",
        &json!({"percentage": 70, "status": "Discharging"}),
    );
    app.apply_strip_value("brightness", "brightnessState", &json!({"screen": 60}));
    let visible = app.strip.state.visible_names();
    assert!(visible.contains(&"battery".to_string()));
    assert!(visible.contains(&"brightness".to_string()));
    app.apply_strip_value(
        "mpris",
        "mprisState",
        &json!({"event": [{
            "noPlayer": false,
            "playing": true,
            "player": "spotify",
            "title": "Track One",
            "artist": "Artist",
            "positionUs": 30_000_000,
            "lengthUs": 100_000_000,
            "sampledAtUs": 1
        }]}),
    );
    let visible = app.strip.state.visible_names();
    assert!(visible.contains(&"media".to_string()));
    assert!(visible.contains(&"volume".to_string()));
    let media = app.strip.state.samples.get("media").unwrap();
    assert!(media.available);
    assert_eq!(media.glyph.as_deref(), Some("pause"));
    assert_eq!(media.percent, Some(30.0));
    assert_eq!(app.strip.state.media.player, "spotify");
    assert_eq!(app.strip.state.media.title, "Track One");
    assert!(app.strip.state.media.playing);
    assert!(!app.strip.state.media.no_player);
    let cells = app.strip.state.render_cells();
    assert!(cells.iter().any(|cell| {
        cell.name == "media"
            && matches!(
                cell.visual,
                Some(tinshell_dock::render::LiveVisual::Step(ref step))
                    if matches!(
                        step.icon,
                        tinshell_dock::live::StepIcon::Media { playing: true, .. }
                    )
            )
    }));
    app.apply_strip_value(
        "mpris",
        "mprisState",
        &json!({"event": [{
            "noPlayer": true,
            "playing": false,
            "player": "",
            "title": "",
            "artist": "",
            "positionUs": 0,
            "lengthUs": 0,
            "sampledAtUs": 2
        }]}),
    );
    let visible = app.strip.state.visible_names();
    assert!(!visible.contains(&"media".to_string()));
    assert!(!visible.contains(&"volume".to_string()));
    assert!(visible.contains(&"power".to_string()));
    assert!(app.strip.state.media.no_player);
    assert_eq!(
        app.strip
            .state
            .cells
            .iter()
            .find(|cell| cell.name == "media")
            .map(|cell| cell.deactivated),
        Some(true)
    );
    assert_eq!(
        app.strip.state.samples.get("media").map(|s| s.available),
        Some(false)
    );
    app.apply_strip_value("volume", "volumeState", &json!({"available": false}));
    assert_eq!(
        app.strip.state.samples.get("volume").map(|s| s.available),
        Some(false)
    );
    let png = app.render_png(1.0).unwrap();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(app.refresh_local_strip(1_000));
    assert!(!app.refresh_local_strip(1_500));
    assert!(app.refresh_local_strip(2_000));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn poll_session_socket_unwraps_envelopes_for_no_player_and_playing() {
    use std::os::unix::net::UnixListener;
    use tinshell_ipc::applets::{AppletEnvelope, ClientFrame, ServerFrame};

    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    let socket = dir.join("applets-test.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let replies = [
        json!({"event": [{
            "noPlayer": true,
            "playing": false,
            "player": "",
            "title": "",
            "artist": "",
            "positionUs": 0,
            "lengthUs": 0,
            "sampledAtUs": 1
        }]}),
        json!({"event": [{
            "noPlayer": false,
            "playing": true,
            "player": "mpv",
            "title": "Episode",
            "artist": "Show",
            "positionUs": 10_000_000,
            "lengthUs": 40_000_000,
            "sampledAtUs": 2
        }]}),
    ];
    let server = std::thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let hello = tinshell_ipc::read_frame::<_, ClientFrame>(
                &mut stream,
                tinshell_ipc::MAX_FRAME_BYTES,
            )
            .unwrap();
            let ClientFrame::Hello { id, proto } = hello else {
                panic!("expected hello");
            };
            tinshell_ipc::write_frame(
                &mut stream,
                &ServerFrame::Hello {
                    id,
                    proto,
                    pid: 1,
                    user: "greeter".into(),
                    build: None,
                },
                tinshell_ipc::MAX_FRAME_BYTES,
            )
            .unwrap();
            let request = tinshell_ipc::read_frame::<_, ClientFrame>(
                &mut stream,
                tinshell_ipc::MAX_FRAME_BYTES,
            )
            .unwrap();
            let ClientFrame::Request {
                id, domain, member, ..
            } = request
            else {
                panic!("expected request");
            };
            assert_eq!((domain.as_str(), member.as_str()), ("mpris", "mprisState"));
            tinshell_ipc::write_frame(
                &mut stream,
                &ServerFrame::Reply {
                    id,
                    envelope: AppletEnvelope::ok(reply),
                },
                tinshell_ipc::MAX_FRAME_BYTES,
            )
            .unwrap();
        }
    });
    app.session_socket = crate::strip::SessionSocketClient::new(&socket)
        .with_timeout(std::time::Duration::from_secs(3));

    assert!(app.poll_session_socket());
    assert!(app.strip.state.media.no_player);
    assert!(
        !app.strip
            .state
            .visible_names()
            .contains(&"media".to_string())
    );
    assert!(
        !app.strip
            .state
            .visible_names()
            .contains(&"volume".to_string())
    );
    let media_cell = app
        .strip
        .state
        .cells
        .iter()
        .find(|cell| cell.name == "media")
        .unwrap();
    assert!(media_cell.deactivated);

    assert!(app.poll_session_socket());
    assert!(!app.strip.state.media.no_player);
    assert!(app.strip.state.media.playing);
    assert_eq!(app.strip.state.media.player, "mpv");
    assert_eq!(app.strip.state.media.title, "Episode");
    let visible = app.strip.state.visible_names();
    assert!(visible.contains(&"media".to_string()));
    assert!(visible.contains(&"volume".to_string()));
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn volume_probe_is_requested_only_as_a_safety_poll() {
    use tinshell_applets::domains::Domain;

    struct CountingVolume {
        calls: Arc<AtomicUsize>,
    }
    impl Domain for CountingVolume {
        fn name(&self) -> &'static str {
            "volume"
        }
        fn members(&self) -> &'static [&'static str] {
            &["volumeState"]
        }
        fn call(
            &mut self,
            _member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"available": true, "volume": 40, "muted": false, "kind": "speaker"}))
        }
    }

    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    app.backend.register_domain(Box::new(CountingVolume {
        calls: Arc::clone(&calls),
    }));
    assert!(app.refresh_local_strip(1_000));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for now in [2_000, 3_000, 4_000, 5_000] {
        assert!(app.refresh_local_strip(now));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
    assert!(app.refresh_local_strip(6_000));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn greeter_battery_reads_live_sysfs_threshold_over_stale_store() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.backend.register_domain(Box::new(FakeBatteryDomain {
        percentage: 46.0,
        stored: Some(100.0),
    }));
    app.backend.register_domain(Box::new(FakeFsDomain {
        threshold: Some("50\n".to_string()),
    }));
    app.backend.register_domain(Box::new(FakeVolumeDomain));
    isolate_strip_paths(&mut app, &dir);

    assert!(app.refresh_local_strip(1_000));
    assert!(
        app.strip
            .state
            .visible_names()
            .contains(&"battery".to_string())
    );
    app.strip.state.open_panel("battery");
    app.advance_strip(1_300);
    let sample = open_battery_sample(&app.strip.state);
    assert_eq!(sample.percentage, 46.0);
    assert_eq!(sample.value, 50.0);
    assert_eq!(sample.text_value, 50.0);
    assert_eq!(sample.cap, Some(50.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn greeter_battery_threshold_falls_back_to_store_when_sysfs_unreadable() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.backend.register_domain(Box::new(FakeBatteryDomain {
        percentage: 46.0,
        stored: Some(60.0),
    }));
    app.backend
        .register_domain(Box::new(FakeFsDomain { threshold: None }));
    app.backend.register_domain(Box::new(FakeVolumeDomain));
    isolate_strip_paths(&mut app, &dir);

    assert!(app.refresh_local_strip(1_000));
    app.strip.state.open_panel("battery");
    app.advance_strip(1_300);
    let sample = open_battery_sample(&app.strip.state);
    assert_eq!(sample.value, 60.0);
    assert_eq!(sample.text_value, 60.0);
    assert_eq!(sample.cap, Some(60.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn greeter_battery_threshold_defaults_unverified_when_sources_missing() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.backend.register_domain(Box::new(FakeBatteryDomain {
        percentage: 46.0,
        stored: None,
    }));
    app.backend
        .register_domain(Box::new(FakeFsDomain { threshold: None }));
    app.backend.register_domain(Box::new(FakeVolumeDomain));
    isolate_strip_paths(&mut app, &dir);

    assert!(app.refresh_local_strip(1_000));
    app.strip.state.open_panel("battery");
    app.advance_strip(1_300);
    let sample = open_battery_sample(&app.strip.state);
    assert_eq!(sample.value, 100.0);
    assert_eq!(sample.text_value, 100.0);
    assert_eq!(sample.cap, None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn window_specs_follow_the_run_mode_and_development_names() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let login =
        GreeterApp::mount_with_sessions(environment.clone(), RunMode::Login, &[], vec![]).unwrap();
    let specs = login.window_specs();
    assert_eq!(specs.len(), 1);
    match &specs[0].kind {
        WindowKind::Layer(layer) => {
            assert!(layer.namespace.starts_with("tinshell-v2-dev-"));
            assert_eq!(
                layer.keyboard,
                tinshell_window::KeyboardInteractivity::Exclusive
            );
        }
        other => panic!("expected layer window, got {other:?}"),
    }
    let mut lock =
        GreeterApp::mount_with_sessions(environment.clone(), RunMode::Lock, &[], vec![]).unwrap();
    lock.set_outputs(vec!["DP-1".into(), "HDMI-A-1".into()]);
    let specs = lock.window_specs();
    assert_eq!(specs.len(), 2);
    assert!(matches!(specs[0].kind, WindowKind::SessionLock(_)));
    let preview =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![]).unwrap();
    let specs = preview.window_specs();
    match &specs[0].kind {
        WindowKind::Xdg { app_id, title, .. } => {
            assert!(app_id.starts_with("io.Astal.greeter.v2dev."));
            assert_eq!(title, crate::window::PREVIEW_TITLE);
        }
        other => panic!("expected xdg window, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn window_application_exposes_bindings_renders_and_tracks_configure() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    let bindings = app.window_bindings();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].key, "greeter-0");
    let surface = app.render_window(&bindings[0].key, 440, 600, 1.0).unwrap();
    assert!(surface.width() > 0 && surface.height() > 0);
    app.window_event(
        &bindings[0].key,
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 900,
            height: 620,
        },
    );
    assert_eq!(app.screen_size, (900.0, 620.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn keyboard_and_pointer_events_route_through_card_actions() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.card.user.set_text("");
    let mods = Modifiers::default();
    assert_eq!(
        app.route_key(Key::Character('a'), &mods, false),
        CardAction::None
    );
    assert_eq!(app.card.user.text(), "a");
    let eye_point = crate::render::widget_centre(
        &app.card_layout(),
        tinshell_ui::WidgetId(crate::render::ID_EYE),
    )
    .unwrap();
    assert_eq!(
        app.route_click(eye_point),
        CardAction::PasswordVisibility(true)
    );
    app.route_pointer_move(eye_point);
    assert_eq!(
        app.card.hovered,
        Some(tinshell_ui::WidgetId(crate::render::ID_EYE))
    );
    app.route_pointer_leave();
    assert!(app.card.hovered.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn window_pointer_events_drive_strip_panels_and_keep_card_clicks() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    let actions: Arc<std::sync::Mutex<Vec<StripAction>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = actions.clone();
    app.strip_action_sink = Some(Box::new(move |action| {
        captured.lock().unwrap().push(action.clone());
    }));
    let key = app.window_bindings()[0].key.clone();
    let (width, height) = app.screen_size;
    let margin = app.settings.dock_margin_bottom;
    let (origin_x, origin_y) = app.strip.state.strip_origin(width, height, margin);
    let config = DockConfig::default();
    let geometry = tinshell_dock::layout::dock_geometry("bottom-middle", &config.layout);
    let icon_size = config.layout.icon_size;
    let power_x = origin_x + icon_size / 2.0;
    let power_y = origin_y + (config.layout.pill_height - icon_size) + icon_size / 2.0;
    let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    let closed_frame = app.render_png(1.0).unwrap();
    app.window_event(&key, &pointer(PointerKind::Press(0x110), power_x, power_y));
    assert_eq!(app.strip.state.panel_name(), Some("power"));
    let start = app.strip.state.now_ms();
    app.advance_strip(start + config.timing.pill_anim as u64 + 1);
    let open_frame = app.render_png(1.0).unwrap();
    assert_ne!(closed_frame, open_frame);
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), power_x, power_y),
    );
    assert!(actions.lock().unwrap().is_empty());

    let shutdown_y =
        origin_y + tinshell_dock::panels::value_to_icon_centre_y(&config, &geometry, 2.0, 0.0, 3.0);
    app.window_event(
        &key,
        &pointer(PointerKind::Press(0x110), power_x, shutdown_y),
    );
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), power_x, shutdown_y),
    );
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[StripAction::Power("reboot".into())]
    );

    let eye_point = crate::render::widget_centre(
        &app.card_layout(),
        tinshell_ui::WidgetId(crate::render::ID_EYE),
    )
    .unwrap();
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), eye_point.x, eye_point.y),
    );
    assert!(app.card.password_visible());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn strip_pointer_open_schedules_strip_frame_deadlines_and_settles() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    let key = app.window_bindings()[0].key.clone();
    let (width, height) = app.screen_size;
    let margin = app.settings.dock_margin_bottom;
    let (origin_x, origin_y) = app.strip.state.strip_origin(width, height, margin);
    let config = DockConfig::default();
    let icon_size = config.layout.icon_size;
    let power_x = origin_x + icon_size / 2.0;
    let power_y = origin_y + (config.layout.pill_height - icon_size) + icon_size / 2.0;
    let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    let start = app.strip.state.now_ms();
    app.window_event(&key, &pointer(PointerKind::Press(0x110), power_x, power_y));
    assert_eq!(app.strip.state.panel_name(), Some("power"));
    assert!(app.strip.state.panel.is_animating());
    let mut deadline = app
        .next_strip_deadline_ms()
        .expect("strip open frame deadline");
    assert!(deadline > start);
    let mut frames = 0usize;
    while app.strip.state.panel.is_animating() {
        assert!(frames < 100, "open animation did not settle");
        app.advance_strip(deadline);
        frames += 1;
        let growth = app.strip.state.panel.growth;
        if app.strip.state.panel.is_animating() {
            assert!(growth > 0.0 && growth < 1.0);
            deadline = app
                .next_strip_deadline_ms()
                .expect("strip open frame deadline");
        } else {
            assert_eq!(growth, 1.0);
        }
    }
    let open_end = start + config.timing.pill_anim as u64;
    assert_eq!(deadline, open_end);
    assert!(frames >= 17, "strip open frames {frames}");
    assert_eq!(app.next_strip_deadline_ms(), None);

    app.strip_pointer_leave();
    assert!(app.strip.state.panel.closing);
    let mut close_frames = 0usize;
    while app.strip.state.panel_name().is_some() {
        assert!(close_frames < 100, "close animation did not settle");
        let next = app
            .next_strip_deadline_ms()
            .expect("strip close frame deadline");
        assert!(next > open_end && next <= open_end + config.timing.pill_anim as u64);
        app.advance_strip(next);
        close_frames += 1;
    }
    assert!(close_frames >= 17, "strip close frames {close_frames}");
    assert_eq!(app.strip.state.panel.growth, 0.0);
    assert_eq!(app.next_strip_deadline_ms(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn login_card_ignores_modifier_key_events_and_keeps_typing() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.card.user.set_text("");
    let key = app.window_bindings()[0].key.clone();
    for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(keysym),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(keysym),
                utf8: None,
                pressed: false,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
    }
    assert_eq!(app.card.user.text(), "");
    app.window_event(
        &key,
        &WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(0xff51),
            utf8: None,
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        },
    );
    assert_eq!(app.card.user.text(), "");
    app.window_event(&key, &char_key_event('a'));
    assert_eq!(app.card.user.text(), "a");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn password_and_credentials_never_appear_in_status_output() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    app.card.password.set_text("super-secret-value");
    let registry = app.register_commands();
    let reply = registry.invoke(&mut app, &["greeter".into(), "status".into()]);
    let text = reply.stdout().unwrap_or_default();
    assert!(!text.contains("super-secret-value"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clock_tick_aligns_deadline_and_recovers_after_wall_jump() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    let time_format = app.settings.time_format.clone();
    let date_format = app.settings.date_format.clone();

    let wall_ms = 1_722_988_800_400i64;
    let (time, date) = clock_strings(wall_ms.div_euclid(1000), &time_format, &date_format);
    assert!(app.tick_clock_at(wall_ms, 100));
    assert_eq!(app.clock_time, time);
    assert_eq!(app.clock_date, date);
    assert_eq!(app.clock_next_deadline_ms, Some(700));

    for step in 1..=10u64 {
        let now_ms = 100 + step * 50;
        assert!(!app.tick_clock_at(wall_ms + step as i64 * 50, now_ms));
        assert_eq!(app.clock_next_deadline_ms, Some(700));
    }

    // Suspend/resume: the monotonic clock advances only 50 ms while the
    // wall clock jumps 61 s, before the old deadline at mono 700.
    let jumped_wall_ms = wall_ms + 61_000;
    let jump_time = clock_strings(jumped_wall_ms.div_euclid(1000), &time_format, &date_format);
    assert!(app.tick_clock_at(jumped_wall_ms, 650));
    assert_eq!(app.clock_time, jump_time.0);
    assert_eq!(app.clock_date, jump_time.1);
    // Realigned to the next wall second: 600 ms after the jump lands now
    // at mono 1250, not the stale pre-suspend deadline.
    assert_eq!(app.clock_next_deadline_ms, Some(1_250));
    assert!(!app.tick_clock_at(jumped_wall_ms + 100, 750));
    assert_eq!(app.clock_next_deadline_ms, Some(1_250));
    let _ = app.tick_clock_at(jumped_wall_ms + 600, 1_250);
    assert_eq!(app.clock_next_deadline_ms, Some(2_250));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn strip_config_cache_reuses_builds_and_invalidates_on_store_change() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![session()])
            .unwrap();
    let _ = app.next_deadline_ms();
    let _ = app.advance_strip(100);
    let builds = app.strip_config_builds.get();
    for step in 0..10u64 {
        let _ = app.next_deadline_ms();
        let _ = app.advance_strip(100 + step * 16);
    }
    assert_eq!(
        app.strip_config_builds.get(),
        builds,
        "repeated ticks reuse cache"
    );
    let path = app.env.paths.config_file("dock");
    app.dock_config = Some(tinshell_config::ConfigStore::new(
        path,
        tinshell_dock::config::schema(),
        tinshell_dock::config::defaults(),
    ));
    let _ = app.next_deadline_ms();
    assert_eq!(app.strip_config_builds.get(), builds + 1);
    app.dock_config
        .as_mut()
        .unwrap()
        .set("layout.iconSize", json!(20))
        .unwrap();
    let _ = app.next_deadline_ms();
    assert_eq!(
        app.strip_config_builds.get(),
        builds + 2,
        "changed dock config rebuilds cached DockConfig"
    );
    let _ = app.advance_strip(400);
    assert_eq!(app.strip_config_builds.get(), builds + 2);
    let _ = std::fs::remove_dir_all(dir);
}
