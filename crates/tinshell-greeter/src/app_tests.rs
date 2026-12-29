use super::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tinshell_app::AppIdentity;
use tinshell_dock::DockConfig;
use tinshell_ipc::{Call, Reply, Request};
use tinshell_paths::{MapEnv, Paths};
use tinshell_services::greetd::{GreetdError, Request as GreetdRequest, Response};
use tinshell_services::pam::{PamOutcome, PamReport};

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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("alice");
    let message = app.submit_preview_for("greeter-0").unwrap();
    assert_eq!(message, "Preview: would start Hyprland as alice");
    assert!(!app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY).busy);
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
fn lock_wallpaper_queries_publishes_per_user_and_paints_the_backdrop() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let paths = environment.paths.clone();
    std::fs::create_dir_all(&paths.greeter_dir).unwrap();
    let users = crate::wallpaper::users_dir(&paths.greeter_dir);
    std::fs::create_dir_all(&users).unwrap();
    let source = dir.join("current.png");
    std::fs::write(&source, b"new-wallpaper").unwrap();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    let owner = crate::login::owner_user_name();
    let source_text = source.to_string_lossy().to_string();
    let queried = app.prepare_lock_wallpaper_with(&mut |argv| {
        assert_eq!(argv, ["awww", "query"]);
        Some(format!(
            ": eDP-1: 1440x900, scale: 2, currently displaying: image: {source_text}\n"
        ))
    });
    let expected = crate::wallpaper::user_wallpaper_path(&paths.greeter_dir, &owner).unwrap();
    assert_eq!(queried.as_deref(), Some(expected.as_path()));
    assert_eq!(std::fs::read(&expected).unwrap(), b"new-wallpaper");
    let source_record = app
        .wallpapers
        .get(&owner)
        .and_then(|source| source.as_ref())
        .map(|source| source.path.clone());
    assert_eq!(source_record.as_deref(), Some(expected.as_path()));
    let none = app.prepare_lock_wallpaper_with(&mut |_| None);
    assert_eq!(none.as_deref(), Some(expected.as_path()));
    let preview =
        GreeterApp::mount_with_sessions(env(), RunMode::PreviewLock, &[], vec![]).unwrap();
    assert!(preview.wallpaper_for_card(preview.status_card()).is_none());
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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("owner");
    let message = app.submit_preview_for("greeter-0").unwrap();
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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("alice");
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .password
        .set_text("secret");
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
    let outcome = app.submit_login_for("greeter-0", &mut transport).unwrap();
    assert!(matches!(outcome, AuthOutcome::SessionStarted { .. }));
    assert_eq!(std::fs::read_to_string(&last_user_path).unwrap(), "alice\n");
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .status
            .as_ref()
            .map(|status| status.text.as_str()),
        Some("Logging in...")
    );
    assert!(app.take_handoff_request());
    assert!(!app.take_handoff_request());
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .last_user,
        "alice"
    );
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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("owner");
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .password
        .set_text("wrong");
    let mut auth = FakeAuth {
        report: PamReport {
            outcome: PamOutcome::AuthFailed,
            code: 7,
            message: "Authentication failure".into(),
        },
    };
    let outcome = app.submit_lock_for("greeter-0", &mut auth).unwrap();
    assert!(matches!(outcome, AuthOutcome::AuthFailed(_)));
    assert!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .error_state
    );
    assert!(!app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY).busy);
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .password
        .set_text("secret");
    let mut ok = FakeAuth {
        report: PamReport {
            outcome: PamOutcome::Success,
            code: 0,
            message: "success".into(),
        },
    };
    let outcome = app.submit_lock_for("greeter-0", &mut ok).unwrap();
    assert_eq!(outcome, AuthOutcome::Unlocked);
    assert_eq!(app.unlock_effect(), LockEffect::DeferQuit);
    assert!(app.take_deferred_quit());
    assert!(!app.env.paths.greeter_last_user_path().exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[derive(Clone)]
struct EngineFakes {
    power_actions: Arc<std::sync::Mutex<Vec<String>>>,
}

struct GateBattery {
    percentage: f64,
    threshold: Option<f64>,
}
impl tinshell_applets::domains::Domain for GateBattery {
    fn name(&self) -> &'static str {
        "battery"
    }
    fn members(&self) -> &'static [&'static str] {
        &[
            "batteryState",
            "chargeThresholdStore.reload",
            "chargeThresholdStore.get",
            "chargeThresholdStore.set",
        ]
    }
    fn call(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        Ok(match member {
            "batteryState" => json!({
                "percentage": self.percentage,
                "status": "Discharging",
                "wattage": 4.5
            }),
            "chargeThresholdStore.reload" => Value::Null,
            "chargeThresholdStore.get" => self.threshold.map(Value::from).unwrap_or(Value::Null),
            "chargeThresholdStore.set" => {
                self.threshold = args.get(1).and_then(Value::as_f64);
                Value::Bool(true)
            }
            _ => Value::Null,
        })
    }
}

struct GateFs {
    threshold: Option<String>,
}
impl tinshell_applets::domains::Domain for GateFs {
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
        Ok(match member {
            "readFileAsync" => Value::String(self.threshold.clone().unwrap_or_default()),
            "writeFileAsync" => Value::Bool(true),
            "readUserFileAsync" => json!({"ok": false, "contents": ""}),
            "writeUserFileAsync" => Value::Bool(false),
            _ => Value::Null,
        })
    }
}

struct GateBrightness {
    screen: f64,
    error: Option<String>,
    writes: Arc<std::sync::Mutex<Vec<f64>>>,
}
impl tinshell_applets::domains::Domain for GateBrightness {
    fn name(&self) -> &'static str {
        "brightness"
    }
    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }
    fn call(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        if member == "brightnessState" {
            return Ok(json!({"screen": self.screen}));
        }
        let value = args.first().and_then(Value::as_f64).unwrap_or(0.0);
        self.writes.lock().unwrap().push(value);
        if let Some(message) = &self.error {
            return Err(tinshell_ipc::applets::AppletError {
                kind: tinshell_ipc::applets::AppletErrorKind::CallFailed,
                message: message.clone(),
            });
        }
        self.screen = value;
        Ok(Value::Null)
    }
}

struct GateCpu;
impl tinshell_applets::domains::Domain for GateCpu {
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
        Ok(match member {
            "cpuUtilization" => json!(25),
            "ramUtilization" => json!(40),
            "cpuTemperature" => json!(55),
            _ => Value::Null,
        })
    }
}

struct GateSystem;
impl tinshell_applets::domains::Domain for GateSystem {
    fn name(&self) -> &'static str {
        "system"
    }
    fn members(&self) -> &'static [&'static str] {
        &["systemTick", "systemUptime", "gpuColour", "gpuTelemetry"]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        Ok(match member {
            "systemTick" => json!({"gpuStatus": null}),
            "systemUptime" => json!(3600),
            "gpuTelemetry" => json!({"status": null, "usagePct": null, "vramPct": null}),
            "gpuColour" => json!("none"),
            _ => Value::Null,
        })
    }
}

struct GateVolume {
    available: bool,
}
impl tinshell_applets::domains::Domain for GateVolume {
    fn name(&self) -> &'static str {
        "volume"
    }
    fn members(&self) -> &'static [&'static str] {
        &["volumeState", "sinkReady", "setVolume", "setMuted"]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        Ok(match member {
            "volumeState" => json!({
                "available": self.available,
                "volume": 42,
                "muted": false,
                "kind": "speaker"
            }),
            "sinkReady" => json!(self.available),
            _ => Value::Null,
        })
    }
}

struct GateMpris {
    player: Arc<std::sync::Mutex<Option<Value>>>,
}
impl tinshell_applets::domains::Domain for GateMpris {
    fn name(&self) -> &'static str {
        "mpris"
    }
    fn members(&self) -> &'static [&'static str] {
        &["mprisState", "playPause", "next", "previous"]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        if member != "mprisState" {
            return Ok(Value::Null);
        }
        let state = self.player.lock().unwrap().clone();
        Ok(match state {
            Some(value) => json!({"event": [value]}),
            None => json!({"event": [{
                "noPlayer": true,
                "playing": false,
                "player": "",
                "title": "",
                "artist": "",
                "positionUs": 0,
                "lengthUs": 0,
                "sampledAtUs": 1
            }]}),
        })
    }
}

struct GatePower {
    error: Option<String>,
    actions: Arc<std::sync::Mutex<Vec<String>>>,
}
impl tinshell_applets::domains::Domain for GatePower {
    fn name(&self) -> &'static str {
        "power"
    }
    fn members(&self) -> &'static [&'static str] {
        &[
            "executePowerAction",
            "isInhibitActive",
            "restoreInhibitState",
        ]
    }
    fn call(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        match member {
            "executePowerAction" => {
                if let Some(action) = args.first().and_then(Value::as_str) {
                    self.actions.lock().unwrap().push(action.to_string());
                }
                match &self.error {
                    Some(message) => Err(tinshell_ipc::applets::AppletError {
                        kind: tinshell_ipc::applets::AppletErrorKind::CallFailed,
                        message: message.clone(),
                    }),
                    None => Ok(Value::Null),
                }
            }
            "isInhibitActive" => Ok(json!(false)),
            _ => Ok(Value::Null),
        }
    }
}

struct GatePowerProfile {
    profile: String,
}
impl tinshell_applets::domains::Domain for GatePowerProfile {
    fn name(&self) -> &'static str {
        "power-profile"
    }
    fn members(&self) -> &'static [&'static str] {
        &[
            "profileStore.path",
            "profileStore.get",
            "profileStore.ready",
            "profileStore.set",
            "profileStore.reload",
            "profileStore.dump",
            "readProfile",
            "writeProfile",
            "onProfileChanged",
        ]
    }
    fn call(
        &mut self,
        member: &str,
        _args: &[Value],
    ) -> Result<Value, tinshell_ipc::applets::AppletError> {
        Ok(match member {
            "readProfile" => json!(self.profile),
            "profileStore.get" => json!(false),
            _ => Value::Null,
        })
    }
}

fn install_engine_fakes(
    app: &mut GreeterApp,
    player: Option<Value>,
    power_error: Option<&str>,
    brightness_error: Option<&str>,
) -> EngineFakes {
    let backend = &mut app.strip.engine.backend;
    let power_actions = Arc::new(std::sync::Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(std::sync::Mutex::new(Vec::new()));
    backend.register_domain(Box::new(GateBattery {
        percentage: 46.0,
        threshold: Some(60.0),
    }));
    backend.register_domain(Box::new(GateFs {
        threshold: Some("50\n".to_string()),
    }));
    backend.register_domain(Box::new(GateBrightness {
        screen: 70.0,
        error: brightness_error.map(str::to_string),
        writes: Arc::clone(&brightness_writes),
    }));
    backend.register_domain(Box::new(GateCpu));
    backend.register_domain(Box::new(GateSystem));
    backend.register_domain(Box::new(GateVolume { available: true }));
    backend.register_domain(Box::new(GateMpris {
        player: Arc::new(std::sync::Mutex::new(player)),
    }));
    backend.register_domain(Box::new(GatePower {
        error: power_error.map(str::to_string),
        actions: Arc::clone(&power_actions),
    }));
    backend.register_domain(Box::new(GatePowerProfile {
        profile: "balanced".to_string(),
    }));
    let _ = brightness_writes;
    EngineFakes { power_actions }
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
    install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(1_000);
    let visible = app.strip.visible_names();
    assert_eq!(
        visible,
        vec!["battery", "performance", "brightness", "power"]
    );
    assert!(!visible.contains(&"media".to_string()));
    assert!(!visible.contains(&"volume".to_string()));

    let player = json!({
        "noPlayer": false,
        "playing": true,
        "player": "spotify",
        "title": "Track One",
        "artist": "Artist",
        "positionUs": 30_000_000,
        "lengthUs": 100_000_000,
        "sampledAtUs": 1
    });
    app.strip
        .engine
        .backend
        .register_domain(Box::new(GateMpris {
            player: Arc::new(std::sync::Mutex::new(Some(player))),
        }));
    app.refresh_local_strip(2_000);
    for step in 1..=700u64 {
        app.advance_strip(2_000 + step * 16);
    }
    let after_player = 2_000 + 700 * 16;
    let visible = app.strip.visible_names();
    assert!(visible.contains(&"media".to_string()));
    assert!(visible.contains(&"volume".to_string()));
    let media = app.strip.engine.samples.get("media").unwrap();
    assert!(matches!(
        media.visual,
        Some(tinshell_dock::render::LiveVisual::Step(ref step))
            if matches!(
                step.icon,
                tinshell_dock::live::StepIcon::Media { playing: true, .. }
            )
    ));
    assert_eq!(app.strip.engine.models.media.title, "Track One");
    assert_eq!(app.strip.engine.models.media.player, "spotify");
    let png = app.render_png(1.0).unwrap();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

    app.strip
        .engine
        .backend
        .register_domain(Box::new(GateMpris {
            player: Arc::new(std::sync::Mutex::new(None)),
        }));
    app.refresh_local_strip(after_player + 100);
    for step in 1..=700u64 {
        app.advance_strip(after_player + 100 + step * 16);
    }
    let visible = app.strip.visible_names();
    assert!(!visible.contains(&"media".to_string()));
    assert!(!visible.contains(&"volume".to_string()));
    assert!(visible.contains(&"power".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn strip_activity_pauses_only_when_applets_finish_hiding_and_resumes_when_visible() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(1_000);
    let track = json!({
        "noPlayer": false,
        "playing": true,
        "player": "mpv",
        "title": "Track",
        "artist": "Artist",
        "positionUs": 10_000_000,
        "lengthUs": 40_000_000,
        "sampledAtUs": 1
    });
    app.strip
        .engine
        .backend
        .register_domain(Box::new(GateMpris {
            player: Arc::new(std::sync::Mutex::new(Some(track))),
        }));
    app.refresh_local_strip(2_000);
    for step in 1..=80u64 {
        app.advance_strip(2_000 + step * 16);
    }
    assert!(app.strip.visible_names().contains(&"media".to_string()));
    assert!(app.strip.visible_names().contains(&"volume".to_string()));
    assert!(
        app.strip
            .engine
            .live
            .applet("volume")
            .is_some_and(|applet| applet.visible)
    );
    assert!(app.strip.engine.models.media.progress_next_ms.is_some());
    app.strip.engine.backend_poll_deadlines.clear();

    app.strip.engine.models.media.hidden = true;
    let mut t = 2_000 + 80 * 16;
    let mut saw_active_while_hiding = false;
    let mut saw_hidden = false;
    for _ in 1..=700u64 {
        t += 16;
        app.advance_strip(t);
        if app.strip.engine.row.applet_activity_visible("media") {
            saw_active_while_hiding = true;
            assert!(
                app.strip
                    .engine
                    .live
                    .applet("volume")
                    .is_some_and(|applet| applet.visible),
                "volume stays active while hiding at {t}"
            );
            assert!(
                app.strip.engine.models.applet_visible("media"),
                "media stays active while hiding at {t}"
            );
            assert!(
                app.strip.engine.models.media.progress_next_ms.is_some(),
                "hiding media keeps progress armed at {t}"
            );
        } else {
            saw_hidden = true;
            assert!(
                app.strip
                    .engine
                    .live
                    .applet("volume")
                    .is_some_and(|applet| !applet.visible),
                "hidden volume pauses at {t}"
            );
            assert!(!app.strip.engine.models.applet_visible("media"));
            assert!(app.strip.engine.models.media.progress_next_ms.is_none());
            if !app.strip.engine.row.is_animating() {
                break;
            }
        }
    }
    assert!(saw_active_while_hiding);
    assert!(saw_hidden);
    assert!(!app.strip.visible_names().contains(&"media".to_string()));
    assert!(
        app.strip
            .engine
            .live
            .applet("volume")
            .is_some_and(|applet| !applet.visible)
    );
    assert!(app.strip.engine.models.media.progress_next_ms.is_none());
    assert!(
        app.strip
            .engine
            .models
            .next_deadline_ms(t as f64, &app.strip.engine.config)
            .is_none(),
        "fully hidden strip arms no model deadlines"
    );

    app.strip.engine.models.media.hidden = false;
    assert!(!app.strip.engine.row.applet_activity_visible("media"));
    assert!(app.strip.engine.models.media.progress_next_ms.is_none());
    let mut resumed = false;
    for _ in 1..=700u64 {
        t += 16;
        app.advance_strip(t);
        if app.strip.engine.row.applet_activity_visible("media") {
            resumed = true;
            assert!(
                app.strip
                    .engine
                    .live
                    .applet("volume")
                    .is_some_and(|applet| applet.visible),
                "returning volume resumes when visible at {t}"
            );
            assert!(app.strip.engine.models.applet_visible("media"));
            assert!(
                app.strip.engine.models.media.progress_next_ms.is_some(),
                "returning media arms progress immediately at {t}"
            );
            assert!(
                app.strip
                    .engine
                    .models
                    .next_deadline_ms(t as f64, &app.strip.engine.config)
                    .is_some(),
                "returning media arms deadlines at {t}"
            );
            break;
        } else {
            assert!(!app.strip.engine.models.applet_visible("media"));
            assert!(app.strip.engine.models.media.progress_next_ms.is_none());
        }
    }
    assert!(resumed);
    assert!(app.strip.visible_names().contains(&"media".to_string()));
    assert!(app.strip.visible_names().contains(&"volume".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn strip_visibility_movement_blocks_pointer_and_touch_until_settle() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(1_000);
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let power_point = |app: &GreeterApp| {
        let (ox, oy) = app.strip.engine.origin();
        let entry = app.strip.engine.row.entry("power").unwrap();
        let slot = entry.slot - app.strip.engine.router.band_start;
        (ox + slot + icon / 2.0, oy + pill - icon + icon / 2.0)
    };
    let (x, y) = power_point(&app);
    assert!(app.strip.pointer_enter(x, y, 1_000));
    assert_eq!(
        app.strip.engine.router.hover_target.as_deref(),
        Some("power")
    );
    app.strip.engine.set_touch_hold(9, true, 1_000.0);

    // Media appears; the strip applets move and input is locked until settle.
    app.strip.engine.backend_poll_deadlines.clear();
    app.strip.engine.models.media.hidden = false;
    app.strip.engine.models.media.no_player = false;
    app.strip.engine.models.media.despawned = false;
    app.advance_strip(1_016);
    assert!(app.strip.engine.row.blocks_interaction());
    assert!(app.strip.engine.row.is_animating());
    assert!(app.strip.engine.router.hover_target.is_none());
    assert!(app.strip.engine.touch_holds.is_empty());
    assert!(!app.strip.pointer_press(x, y, false, 1_016));
    assert!(!app.strip.pointer_press(x, y, true, 1_016));
    assert!(!app.strip.pointer_enter(x, y, 1_016));
    assert!(!app.strip.pointer_move(x, y, 1_016));
    assert!(app.strip.panel_name().is_none());
    let mut t = 1_016u64;
    let max_frames = 900;
    for _ in 0..max_frames {
        t += 16;
        app.advance_strip(t);
        if !app.strip.engine.row.blocks_interaction() && !app.strip.engine.row.is_animating() {
            break;
        }
    }
    assert!(!app.strip.engine.row.blocks_interaction());
    assert!(app.strip.visible_names().contains(&"media".to_string()));
    let (x, y) = power_point(&app);
    assert!(app.strip.pointer_press(x, y, false, t));
    assert_eq!(app.strip.panel_name(), Some("power"));
    assert!(app.strip.pointer_release(x, y, t + 1));
    app.strip.engine.close_open_panel(t as f64 + 2.0);
    app.strip.engine.refresh_live_samples(t + 2);

    // Media leaving moves the applets back and blocks input again.
    app.strip.engine.models.media.hidden = true;
    app.advance_strip(t + 16);
    let t = t + 16;
    assert!(app.strip.engine.row.blocks_interaction());
    let (x, y) = power_point(&app);
    assert!(!app.strip.pointer_press(x, y, false, t));
    assert!(!app.strip.pointer_press(x, y, true, t));
    assert!(app.strip.panel_name().is_none());
    let mut t = t;
    for _ in 0..max_frames {
        t += 16;
        app.advance_strip(t);
        if !app.strip.engine.row.blocks_interaction() && !app.strip.engine.row.is_animating() {
            break;
        }
    }
    assert!(!app.strip.engine.row.blocks_interaction());
    assert!(!app.strip.visible_names().contains(&"media".to_string()));
    let (x, y) = power_point(&app);
    assert!(app.strip.pointer_press(x, y, false, t));
    assert_eq!(app.strip.panel_name(), Some("power"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn greeter_battery_prefers_machine_store_over_sysfs() {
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
    install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(1_000);
    assert!(app.strip.visible_names().contains(&"battery".to_string()));
    let battery = app.strip.engine.samples.get("battery").unwrap();
    match battery.visual.as_ref().expect("battery sample") {
        tinshell_dock::render::LiveVisual::Battery(sample) => {
            assert_eq!(sample.percentage, 46.0);
            assert_eq!(sample.cap, Some(60.0));
            assert!(sample.wattage.is_some());
        }
        _ => panic!("expected battery sample"),
    }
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
    install_engine_fakes(&mut app, None, None, None);
    app.strip
        .engine
        .backend
        .register_domain(Box::new(GateFs { threshold: None }));
    app.advance_strip(1_000);
    let battery = app.strip.engine.samples.get("battery").unwrap();
    match battery.visual.as_ref().expect("battery sample") {
        tinshell_dock::render::LiveVisual::Battery(sample) => {
            assert_eq!(sample.cap, Some(60.0));
        }
        _ => panic!("expected battery sample"),
    }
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
    let fakes = install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(1_000);
    let key = app.window_bindings()[0].key.clone();
    let config = DockConfig::default();
    let geometry = tinshell_dock::layout::dock_geometry("bottom-middle", &config.layout);
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let (ox, oy) = app.strip.engine.origin();
    let entry = app.strip.engine.row.entry("power").unwrap().clone();
    let slot = entry.slot - app.strip.engine.router.band_start;
    let power_x = ox + slot + icon / 2.0;
    let power_y = oy + pill - icon + icon / 2.0;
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
    assert_eq!(app.strip.panel_name(), Some("power"));
    let start = app.strip.now_ms();
    app.advance_strip(start + config.timing.pill_anim as u64 + 1);
    let open_frame = app.render_png(1.0).unwrap();
    assert_ne!(closed_frame, open_frame);
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), power_x, power_y),
    );

    let shutdown_y =
        oy + tinshell_dock::panels::value_to_icon_centre_y(&config, &geometry, 3.0, 0.0, 3.0);
    app.window_event(
        &key,
        &pointer(PointerKind::Press(0x110), power_x, shutdown_y),
    );
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), power_x, shutdown_y),
    );
    for step in 1..=15 {
        let now = app.strip.now_ms() + step * 16;
        app.advance_strip(now);
    }
    assert_eq!(fakes.power_actions.lock().unwrap().as_slice(), ["shutdown"]);

    let eye_point = crate::render::widget_centre(
        &app.card_layout(),
        tinshell_ui::WidgetId(crate::render::ID_EYE),
    )
    .unwrap();
    let now = app.strip.now_ms();
    app.advance_strip(now);
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), eye_point.x, eye_point.y),
    );
    assert!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .password_visible()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn strip_pointer_open_animates_panel_and_leave_grace_closes_it() {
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
    install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(1_000);
    let key = app.window_bindings()[0].key.clone();
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let (ox, oy) = app.strip.engine.origin();
    let entry = app.strip.engine.row.entry("power").unwrap().clone();
    let slot = entry.slot - app.strip.engine.router.band_start;
    let power_x = ox + slot + icon / 2.0;
    let power_y = oy + pill - icon + icon / 2.0;
    let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
        window: tinshell_app::WindowId(1),
        kind,
        source: tinshell_app::InputSource::Pointer,
        x,
        y,
        modifiers: Default::default(),
        serial: None,
    };
    let start = app.strip.now_ms();
    app.window_event(&key, &pointer(PointerKind::Press(0x110), power_x, power_y));
    assert_eq!(app.strip.panel_name(), Some("power"));
    app.window_event(
        &key,
        &pointer(PointerKind::Release(0x110), power_x, power_y),
    );
    assert!(app.strip.engine.live.panel.is_animating());
    let pill_anim = config.timing.pill_anim as u64;
    let mut frames = 0usize;
    while app.strip.engine.live.panel.is_animating() {
        assert!(frames < 100, "open animation did not settle");
        let next = app.strip.now_ms() + 16;
        app.advance_strip(next);
        frames += 1;
    }
    assert!(frames >= 17, "open frames {frames}");
    assert!(app.strip.now_ms() >= start + pill_anim);
    assert_eq!(app.strip.engine.live.panel.growth, 1.0);

    app.window_event(&key, &pointer(PointerKind::Leave, power_x, 0.0));
    assert!(app.strip.engine.live.panel.leave_deadline_ms.is_some());
    let mut close_frames = 0usize;
    while app.strip.panel_name().is_some() {
        assert!(close_frames < 200, "close animation did not settle");
        let next = app.strip.now_ms() + 16;
        app.advance_strip(next);
        close_frames += 1;
    }
    assert_eq!(app.strip.panel_name(), None);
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
        tinshell_window::WindowKind::Layer(layer) => {
            assert!(layer.namespace.starts_with("tinshell-v2-dev-"));
            assert_eq!(
                layer.keyboard,
                tinshell_window::KeyboardInteractivity::Exclusive
            );
            assert!(
                !layer.blur_region.is_empty(),
                "login layer carries the strip pill blur region"
            );
        }
        other => panic!("expected layer window, got {other:?}"),
    }
    let mut lock =
        GreeterApp::mount_with_sessions(environment.clone(), RunMode::Lock, &[], vec![]).unwrap();
    lock.set_outputs(vec!["DP-1".into(), "HDMI-A-1".into()]);
    let specs = lock.window_specs();
    assert_eq!(specs.len(), 2);
    assert!(matches!(
        specs[0].kind,
        tinshell_window::WindowKind::SessionLock(_)
    ));
    let preview =
        GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![]).unwrap();
    let specs = preview.window_specs();
    match &specs[0].kind {
        tinshell_window::WindowKind::Xdg { app_id, title, .. } => {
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
    install_engine_fakes(&mut app, None, None, None);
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
    assert_eq!(app.strip.engine.screen_size(), (900.0, 620.0));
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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("");
    let mods = Modifiers::default();
    assert_eq!(
        app.route_key_for("greeter-0", Key::Character('a'), &mods, false),
        CardAction::None
    );
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .user
            .text(),
        "a"
    );
    let eye_point = crate::render::widget_centre(
        &app.card_layout(),
        tinshell_ui::WidgetId(crate::render::ID_EYE),
    )
    .unwrap();
    assert_eq!(
        app.route_click_for("greeter-0", eye_point),
        CardAction::PasswordVisibility(true)
    );
    app.route_pointer_move_for("greeter-0", eye_point);
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY).hovered,
        Some(tinshell_ui::WidgetId(crate::render::ID_EYE))
    );
    app.route_pointer_leave_for("greeter-0");
    assert!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .hovered
            .is_none()
    );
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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("");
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
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .user
            .text(),
        ""
    );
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
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .user
            .text(),
        ""
    );
    app.window_event(&key, &char_key_event('a'));
    assert_eq!(
        app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
            .user
            .text(),
        "a"
    );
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
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .password
        .set_text("super-secret-value");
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
fn strip_config_reload_updates_engine_layout() {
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
    install_engine_fakes(&mut app, None, None, None);
    app.advance_strip(100);
    assert_eq!(app.strip.engine.config.layout.icon_size, 34.0);
    let path = app.env.paths.config_file("dock");
    let store = tinshell_config::ConfigStore::new(
        path,
        tinshell_dock::config::schema(),
        tinshell_dock::config::defaults(),
    );
    app.dock_config = Some(store);
    app.dock_config
        .as_mut()
        .unwrap()
        .set("layout.iconSize", json!(20))
        .unwrap();
    app.advance_strip(400);
    assert_eq!(app.strip.engine.config.layout.icon_size, 20.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn login_wallpaper_follows_typed_username_and_lock_uses_owner_key() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let greeter_dir = environment.paths.greeter_dir.clone();
    let users = crate::wallpaper::users_dir(&greeter_dir);
    std::fs::create_dir_all(&users).unwrap();
    std::fs::write(users.join("alice.png"), b"alice").unwrap();
    std::fs::write(users.join("alice.json"), br#"{"fit":"fit"}"#).unwrap();
    std::fs::write(users.join("bob.png"), b"bob").unwrap();
    std::fs::write(
        crate::wallpaper::default_wallpaper_path(&greeter_dir),
        b"default",
    )
    .unwrap();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    app.card_mut_for_key(PRIMARY_WINDOW_KEY)
        .user
        .set_text("alic");
    app.route_key_for(
        PRIMARY_WINDOW_KEY,
        Key::Character('e'),
        &Modifiers::default(),
        false,
    );
    let alice = app
        .wallpapers
        .get("alice")
        .and_then(|source| source.as_ref())
        .expect("alice wallpaper resolved");
    assert_eq!(alice.path, users.join("alice.png"));
    assert_eq!(alice.fit, crate::wallpaper::WallpaperFit::Fit);
    app.card_mut_for_key(PRIMARY_WINDOW_KEY)
        .user
        .set_text("bobx");
    app.route_key_for(
        PRIMARY_WINDOW_KEY,
        Key::Backspace,
        &Modifiers::default(),
        false,
    );
    let bob = app
        .wallpapers
        .get("bob")
        .and_then(|source| source.as_ref())
        .expect("bob wallpaper resolved");
    assert_eq!(bob.path, users.join("bob.png"));

    let lock_env = env();
    let lock_dir = lock_env.paths.greeter_dir.clone();
    let lock_users = crate::wallpaper::users_dir(&lock_dir);
    std::fs::create_dir_all(&lock_users).unwrap();
    let owner = crate::login::owner_user_name();
    let owner_path = lock_users.join(format!("{owner}.png"));
    std::fs::write(&owner_path, b"owner").unwrap();
    let lock = GreeterApp::mount_with_sessions(lock_env, RunMode::Lock, &[], vec![]).unwrap();
    let source = lock
        .wallpaper_for_card(lock.status_card())
        .expect("lock owner wallpaper resolved");
    assert_eq!(source.path, owner_path);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(lock_dir.parent().unwrap());
}

struct BlockingAuth {
    release: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    started: Arc<std::sync::atomic::AtomicBool>,
    report: PamReport,
}

impl Authenticator for BlockingAuth {
    fn authenticate(&mut self, _username: &str, _password: &str) -> PamReport {
        self.started.store(true, Ordering::SeqCst);
        let (lock, cvar) = &*self.release;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = cvar.wait(released).unwrap();
        }
        self.report.clone()
    }
}

#[test]
fn slow_lock_pam_runs_off_the_ui_loop_and_keeps_v1_failure_state() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app = GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .password
        .set_text("wrong");
    let release = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let auth = BlockingAuth {
        release: Arc::clone(&release),
        started: Arc::clone(&started),
        report: PamReport {
            outcome: PamOutcome::AuthFailed,
            code: 7,
            message: "Authentication failure".into(),
        },
    };
    let begin = std::time::Instant::now();
    assert!(app.begin_lock_auth_for("greeter-0", Box::new(auth)));
    assert!(
        begin.elapsed() < std::time::Duration::from_millis(200),
        "lock submit must return while PAM waits"
    );
    assert!(app.card_for_window("greeter-0").busy);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !started.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.poll_pending_lock_auth();
    assert!(app.pending_lock_auth.is_some());
    assert!(app.card_for_window("greeter-0").busy);

    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while app.pending_lock_auth.is_some() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.poll_pending_lock_auth();
    }
    assert!(app.pending_lock_auth.is_none());
    let card = app.card_for_window("greeter-0");
    assert!(!card.busy);
    assert!(card.error_state);
    assert_eq!(card.focus, CardFocus::Password);
    assert_eq!(card.password.text(), "wrong");
    assert_eq!(card.password.selection(), Some((0, 5)));
    assert!(matches!(
        app.last_auth_outcome,
        Some(AuthOutcome::AuthFailed(_))
    ));
    assert!(!app.lock.is_unlocked());
    assert!(!app.take_deferred_quit());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unknown_user_and_failed_lock_recovery_fall_back_to_default_wallpaper() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let greeter_dir = environment.paths.greeter_dir.clone();
    std::fs::create_dir_all(crate::wallpaper::users_dir(&greeter_dir)).unwrap();
    let default = crate::wallpaper::default_wallpaper_path(&greeter_dir);
    std::fs::write(&default, b"default").unwrap();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    app.card_mut_for_key(crate::app::PRIMARY_WINDOW_KEY)
        .user
        .set_text("ghos");
    app.route_key_for(
        crate::app::PRIMARY_WINDOW_KEY,
        Key::Character('t'),
        &Modifiers::default(),
        false,
    );
    let unknown = app
        .wallpapers
        .get("ghost")
        .and_then(|source| source.as_ref())
        .expect("unknown user resolves default wallpaper");
    assert_eq!(unknown.path, default);

    let lock_env = env();
    let lock_dir = lock_env.paths.greeter_dir.clone();
    let tmp = lock_dir.parent().unwrap().to_path_buf();
    let users = crate::wallpaper::users_dir(&lock_dir);
    std::fs::create_dir_all(&users).unwrap();
    let lock_default = crate::wallpaper::default_wallpaper_path(&lock_dir);
    std::fs::write(&lock_default, b"default").unwrap();
    let owner = crate::login::owner_user_name();
    let blocked = crate::wallpaper::user_wallpaper_path(&lock_dir, &owner).unwrap();
    std::fs::create_dir_all(&blocked).unwrap();
    let source = tmp.join("current.png");
    std::fs::write(&source, b"wallpaper-bytes").unwrap();
    let mut lock = GreeterApp::mount_with_sessions(lock_env, RunMode::Lock, &[], vec![]).unwrap();
    let source_text = source.to_string_lossy().to_string();
    let resolved = lock.prepare_lock_wallpaper_with(&mut |_| {
        Some(format!(
            ": eDP-1: 1440x900, scale: 2, currently displaying: image: {source_text}\n"
        ))
    });
    assert_eq!(resolved.as_deref(), Some(lock_default.as_path()));
    assert_eq!(
        lock.wallpaper_for_card(lock.status_card())
            .map(|source| source.path.clone()),
        Some(lock_default.clone())
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn visual_generation_advances_on_edits_and_stays_stable_without_changes() {
    let environment = env();
    let dir = environment
        .paths
        .greeter_dir
        .parent()
        .unwrap()
        .to_path_buf();
    let mut app =
        GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()]).unwrap();
    let start = app.window_content_generation("greeter-0");
    assert_eq!(app.window_content_generation("greeter-0"), start);
    app.route_key_for(
        "greeter-0",
        Key::Character('a'),
        &Modifiers::default(),
        false,
    );
    let after_key = app.window_content_generation("greeter-0");
    assert!(after_key > start);
    app.tick_clock_at(1_000, 1_000);
    assert!(app.window_content_generation("greeter-0") >= after_key);
    let _ = std::fs::remove_dir_all(dir);
}
