use super::restart::*;
use super::*;

#[test]
fn resolve_shell_preset_and_sorted_instance_name() {
    let set = resolve_set("shell").unwrap();
    let mut expected: Vec<String> = LONG_RUNNING_APPS
        .iter()
        .map(|app| (*app).to_string())
        .collect();
    expected.sort();
    assert_eq!(set, expected);
    assert_eq!(default_instance_name("shell", &set), "shell");
    let combo = resolve_set("notes,dock,dock").unwrap();
    assert_eq!(combo, vec!["dock".to_string(), "notes".to_string()]);
    assert_eq!(default_instance_name("notes,dock", &combo), "dock.notes");
    assert!(has_eager_member(&combo));
    let lazy_only = resolve_set("notes,files").unwrap();
    assert!(!has_eager_member(&lazy_only));
    assert_eq!(
        default_instance_name("notes,files", &lazy_only),
        "files.notes"
    );
}

#[test]
fn resolve_set_refuses_unknown_and_empty_apps() {
    assert_eq!(resolve_set("").unwrap_err(), "empty app set");
    assert!(
        resolve_set("bogus")
            .unwrap_err()
            .contains("unknown app 'bogus'")
    );
}

#[test]
fn parse_start_options_supports_contract_flags_and_extra_argv() {
    let args = vec![
        "--set".to_string(),
        "notes".to_string(),
        "--name".to_string(),
        "notes".to_string(),
        "--foreground".to_string(),
        "--".to_string(),
        "open".to_string(),
        "foo.md".to_string(),
    ];
    let options = parse_start_options(&args).unwrap();
    assert_eq!(options.set, vec!["notes".to_string()]);
    assert_eq!(options.name, "notes");
    assert!(options.foreground);
    assert_eq!(
        options.extra_argv,
        vec!["open".to_string(), "foo.md".to_string()]
    );

    let positional =
        parse_start_options(&["dock".to_string(), "open".to_string(), "x".to_string()]).unwrap();
    assert_eq!(positional.set, vec!["dock".to_string()]);
    assert_eq!(
        positional.extra_argv,
        vec!["open".to_string(), "x".to_string()]
    );
    let positional = parse_start_options(&["dock".to_string()]).unwrap();
    assert_eq!(positional.set, vec!["dock".to_string()]);
    assert_eq!(positional.name, "dock");
}

#[test]
fn parse_start_options_rejects_unsafe_instance_names() {
    let args = vec![
        "--set".to_string(),
        "dock".to_string(),
        "--name".to_string(),
        "bad/name".to_string(),
    ];
    assert!(parse_start_options(&args).is_err());
}

#[test]
fn default_instance_names_match_sorted_sets() {
    let set = resolve_set("notes,files").unwrap();
    assert_eq!(default_instance_name("notes,files", &set), "files.notes");
}

#[test]
fn host_env_pair_set_omits_shell_for_lazy_only_sets() {
    let dir = std::env::temp_dir().join(format!("tinshell-host-env-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = Paths::resolve(
        &tinshell_paths::MapEnv::new()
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
    let lazy_set = resolve_set("notes").unwrap();
    let pairs = host_env_pairs(&lazy_set, "notes", &paths);
    assert!(!pairs.iter().any(|(key, _)| key == "TINSHELL_SHELL"));
    let eager_set = resolve_set("dock").unwrap();
    let pairs = host_env_pairs(&eager_set, "dock", &paths);
    assert!(
        pairs
            .iter()
            .any(|(key, value)| key == "TINSHELL_SHELL" && value == "1")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[derive(Default)]
struct DemoWindows {
    events: Vec<String>,
    outputs: usize,
}

impl WindowApplication for DemoWindows {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        vec![WindowBinding::new(
            "main",
            tinshell_window::WindowSpec::xdg(
                "demo.test",
                "demo",
                tinshell_window::WindowSizeRules::pinned(20, 10),
            ),
        )]
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        self.events.push(format!("{key}:{event:?}"));
    }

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

    fn output_event(&mut self, _event: &OutputEvent) {
        self.outputs += 1;
    }
}

#[test]
fn host_service_box_attaches_window_bindings_events_and_render() {
    let service = Service::new(
        DemoWindows::default(),
        tinshell_app::CommandRegistry::new("demo"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new_windowed(service);
    let bindings = boxed.window_bindings();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].key, "main");
    boxed.window_event(
        "main",
        &WindowEvent::Configure {
            window: tinshell_app::WindowId(1),
            width: 20,
            height: 10,
        },
    );
    assert_eq!(boxed.service.state.events.len(), 1);
    let surface = boxed.render_window("main", 20, 10, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (20, 10));
    boxed.output_event(&OutputEvent {
        output: tinshell_app::event::OutputInfo::default(),
        change: Default::default(),
    });
    assert_eq!(boxed.service.state.outputs, 1);

    let plain = HostServiceBox::new(
        Service::new(
            DemoWindows::default(),
            tinshell_app::CommandRegistry::new("demo"),
        )
        .unwrap(),
    );
    assert!(plain.window_bindings().is_empty());
}

#[test]
fn host_service_box_forwards_bindings_revision_to_window_app() {
    struct RevisionApp {
        revision: Option<u64>,
    }
    impl WindowApplication for RevisionApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            Vec::new()
        }
        fn window_bindings_revision(&self) -> Option<u64> {
            self.revision
        }
        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
        fn render_window(
            &mut self,
            _key: &str,
            _width: u32,
            _height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            Err("no windows".to_string())
        }
    }
    let service = Service::new(
        RevisionApp { revision: Some(7) },
        tinshell_app::CommandRegistry::new("revision"),
    )
    .unwrap();
    let boxed = HostServiceBox::new_windowed(service)
        .on_window_bindings_revision(|app: &RevisionApp| app.revision);
    assert_eq!(boxed.window_bindings_revision(), Some(7));
    let mut boxed = boxed;
    let app = ServiceWindowApp {
        service: &mut boxed,
    };
    assert_eq!(app.window_bindings_revision(), Some(7));
}

#[test]
fn host_service_fallback_bindings_revision_tracks_window_changes() {
    struct FallbackApp;
    impl WindowApplication for FallbackApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            Vec::new()
        }
        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
        fn render_window(
            &mut self,
            _key: &str,
            _width: u32,
            _height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            Err("no windows".to_string())
        }
    }
    let service =
        Service::new(FallbackApp, tinshell_app::CommandRegistry::new("fallback")).unwrap();
    let mut boxed = HostServiceBox::new_windowed(service);
    let initial = boxed
        .window_bindings_revision()
        .expect("apps without a revision callback get a host revision");
    boxed.poll();
    assert_eq!(
        boxed.window_bindings_revision(),
        Some(initial),
        "idle poll keeps the fallback revision stable"
    );
    boxed.window_event(
        "main",
        &WindowEvent::Focus {
            window: WindowId(1),
            focused: true,
        },
    );
    let after_event = boxed.window_bindings_revision().unwrap();
    assert_ne!(after_event, initial);
    boxed.output_event(&OutputEvent {
        output: tinshell_app::event::OutputInfo::default(),
        change: Default::default(),
    });
    let after_output = boxed.window_bindings_revision().unwrap();
    assert_ne!(after_output, after_event);
    boxed.restore_session();
    let after_restore = boxed.window_bindings_revision().unwrap();
    assert_ne!(after_restore, after_output);

    let explicit =
        Service::new(FallbackApp, tinshell_app::CommandRegistry::new("explicit")).unwrap();
    let boxed = HostServiceBox::new_windowed(explicit)
        .on_window_bindings_revision(|_app: &FallbackApp| None);
    assert_eq!(
        boxed.window_bindings_revision(),
        None,
        "explicit None keeps always-sync semantics"
    );
}

#[test]
fn host_service_poll_redraws_or_idles_on_deadline() {
    struct TimedApp {
        deadline: Option<u64>,
    }
    impl WindowApplication for TimedApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            Vec::new()
        }
        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
        fn render_window(
            &mut self,
            _key: &str,
            _width: u32,
            _height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            Err("no windows".to_string())
        }
    }
    let mut service = Service::new(
        TimedApp { deadline: Some(0) },
        tinshell_app::CommandRegistry::new("timed"),
    )
    .unwrap();
    service.set_hooks(
        tinshell_app::ServiceHooks::new().with_tick(|app: &mut TimedApp, now_ms| {
            if app.deadline.is_some_and(|deadline| deadline <= now_ms) {
                app.deadline = Some(now_ms.saturating_add(60_000));
            }
        }),
    );
    let mut boxed = HostServiceBox::new(service)
        .on_deadline(|app: &TimedApp| app.deadline)
        .redraw_at_deadline();
    boxed.poll();
    assert!(boxed.take_redraw());
    boxed.poll();
    assert!(!boxed.take_redraw());
    boxed.poll();
    assert!(!boxed.take_redraw());
    boxed.service.state.deadline = Some(0);
    boxed.poll();
    assert!(boxed.take_redraw());
    assert!(!boxed.take_redraw());
}

#[test]
fn host_service_deadline_callback_runs_once_per_loop() {
    use std::rc::Rc;

    struct TimedApp {
        deadline: Option<u64>,
    }
    let calls = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&calls);
    let service = Service::new(
        TimedApp {
            deadline: Some(500),
        },
        tinshell_app::CommandRegistry::new("timed"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new(service).on_deadline(move |app: &TimedApp| {
        counter.set(counter.get() + 1);
        app.deadline
    });
    boxed.poll();
    let after_first = calls.get();
    assert_eq!(after_first, 1);
    let _ = boxed.next_wake_ms();
    assert_eq!(calls.get(), after_first);
    boxed.poll();
    assert_eq!(calls.get(), after_first + 1);
    let _ = boxed.next_wake_ms();
    assert_eq!(calls.get(), after_first + 1);
}

#[test]
fn host_service_wake_pending_requests_an_immediate_poll() {
    struct WakeApp {
        wake: bool,
    }
    let service = Service::new(
        WakeApp { wake: false },
        tinshell_app::CommandRegistry::new("wake"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new(service).on_wake_pending(|app: &WakeApp| app.wake);
    assert!(boxed.next_wake_ms().is_none());
    boxed.service.state.wake = true;
    assert_eq!(boxed.next_wake_ms(), Some(0));
}

struct PollTestApp {
    deadline: Option<u64>,
}

impl WindowApplication for PollTestApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        Vec::new()
    }
    fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
    fn render_window(
        &mut self,
        _key: &str,
        _width: u32,
        _height: u32,
        _scale: f64,
    ) -> Result<ImageSurface, String> {
        Err("no windows".to_string())
    }
}

#[test]
fn host_service_redraw_deadline_callback_runs_once_per_idle_poll() {
    use std::rc::Rc;
    let calls = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&calls);
    let mut service = Service::new(
        PollTestApp {
            deadline: Some(600),
        },
        tinshell_app::CommandRegistry::new("timed"),
    )
    .unwrap();
    service.set_hooks(
        ServiceHooks::new().with_tick(|app: &mut PollTestApp, now_ms| {
            if app.deadline.is_some_and(|deadline| deadline <= now_ms) {
                app.deadline = Some(now_ms.saturating_add(600));
            }
        }),
    );
    let mut boxed = HostServiceBox::new(service)
        .on_deadline(move |app: &PollTestApp| {
            counter.set(counter.get() + 1);
            app.deadline
        })
        .redraw_at_deadline();
    boxed.poll();
    assert_eq!(calls.get(), 1);
    assert!(boxed.take_redraw());
    boxed.poll();
    assert_eq!(calls.get(), 2, "idle poll evaluates deadline once");
    assert!(!boxed.take_redraw());
    boxed.service.state.deadline = Some(0);
    boxed.poll();
    assert!(boxed.take_redraw());
    assert_eq!(calls.get(), 4, "due poll checks before and after tick");
}

#[test]
fn host_service_fingerprint_is_gated_on_revision() {
    use std::rc::Rc;
    struct FingerprintApp {
        fingerprint: u64,
        revision: u64,
    }
    let calls = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&calls);
    let service = Service::new(
        FingerprintApp {
            fingerprint: 10,
            revision: 1,
        },
        tinshell_app::CommandRegistry::new("fp"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new(service)
        .on_fingerprint(move |app: &FingerprintApp| {
            counter.set(counter.get() + 1);
            app.fingerprint
        })
        .on_fingerprint_revision(|app: &FingerprintApp| app.revision);
    boxed.poll();
    assert_eq!(calls.get(), 1);
    boxed.poll();
    assert_eq!(
        calls.get(),
        1,
        "unchanged revision skips history fingerprint"
    );
    boxed.service.state.revision = 2;
    boxed.service.state.fingerprint = 11;
    boxed.poll();
    assert_eq!(calls.get(), 2);
    assert!(boxed.take_redraw());
}

#[test]
fn host_service_bindings_revision_skips_closed_window_rebuild() {
    use std::rc::Rc;
    struct BindingApp {
        calls: Rc<Cell<usize>>,
        revision: Option<u64>,
    }
    impl WindowApplication for BindingApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            self.calls.set(self.calls.get() + 1);
            Vec::new()
        }
        fn window_bindings_revision(&self) -> Option<u64> {
            self.revision
        }
        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
        fn render_window(
            &mut self,
            _key: &str,
            _width: u32,
            _height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            Err("no windows".to_string())
        }
    }
    let calls = Rc::new(Cell::new(0usize));
    let service = Service::new(
        BindingApp {
            calls: Rc::clone(&calls),
            revision: Some(0),
        },
        tinshell_app::CommandRegistry::new("bind"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new_windowed(service)
        .on_window_bindings_revision(|app: &BindingApp| app.revision);
    let mut runtime = Runtime::new().unwrap();
    let mut bridge = WindowBridge::new(1.0);
    let window_app = ServiceWindowApp {
        service: &mut boxed,
    };
    bridge.sync(&mut runtime, &window_app).unwrap();
    assert_eq!(calls.get(), 1);
    bridge.sync(&mut runtime, &window_app).unwrap();
    assert_eq!(calls.get(), 1, "unchanged revision reuses cached bindings");
}

#[test]
fn host_poll_timeout_blocks_without_deadlines_and_uses_earliest() {
    let dir = std::env::temp_dir().join(format!("tinshell-host-timeout-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let mut state = empty_host_state(&paths);
    assert!(
        state.poll_timeout().is_none(),
        "no deadlines must block until an event"
    );
    let service = Service::new(
        PollTestApp { deadline: Some(50) },
        tinshell_app::CommandRegistry::new("timed"),
    )
    .unwrap();
    let boxed = HostServiceBox::new(service).on_deadline(|app: &PollTestApp| app.deadline);
    state.services.insert("timed".to_string(), Box::new(boxed));
    let wait = state.poll_timeout().expect("service deadline");
    assert!(wait <= Duration::from_millis(50));
    assert!(wait >= Duration::from_millis(1));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn host_state_attach_wake_forwards_to_services() {
    use std::rc::Rc;
    let dir = std::env::temp_dir().join(format!("tinshell-host-wake-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let called = Rc::new(Cell::new(false));
    let flag = Rc::clone(&called);
    let service = Service::new(
        PollTestApp { deadline: None },
        tinshell_app::CommandRegistry::new("wake"),
    )
    .unwrap();
    let boxed = HostServiceBox::new(service).on_wake_attach(move |_app: &mut PollTestApp, wake| {
        wake.wake();
        flag.set(true);
    });
    let mut state = empty_host_state(&paths);
    state.services.insert("wake".to_string(), Box::new(boxed));
    let runtime = Runtime::new().unwrap();
    state.attach_wake(runtime.control());
    assert!(called.get());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn host_state_attaches_wake_to_services_mounted_after_attach() {
    use std::rc::Rc;
    let dir = std::env::temp_dir().join(format!("tinshell-host-late-wake-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let called = Rc::new(Cell::new(false));
    let flag = Rc::clone(&called);
    let service = Service::new(
        PollTestApp { deadline: None },
        tinshell_app::CommandRegistry::new("late"),
    )
    .unwrap();
    let boxed = HostServiceBox::new(service).on_wake_attach(move |_app: &mut PollTestApp, wake| {
        wake.wake();
        flag.set(true);
    });
    let mut state = empty_host_state(&paths);
    let runtime = Runtime::new().unwrap();
    state.attach_wake(runtime.control());
    assert!(!called.get());
    state.attach_and_insert("late", Box::new(boxed));
    assert!(
        called.get(),
        "service mounted after attach receives the wake handle"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn notifications_fingerprint_tracks_replacement_content_and_centre_state() {
    use tinshell_notifications::notifd::NotificationInput;
    use tinshell_notifications::persistence::MemoryPersistence;

    let dir = std::env::temp_dir().join(format!("tinshell-host-notif-fp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = Paths::resolve(
        &tinshell_paths::MapEnv::new()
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
    let env = AppEnv {
        identity: AppIdentity::development("notifications", "notifications"),
        paths,
    };
    let mut app =
        NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap();
    let empty = notifications_fingerprint(&app);
    let accepted = app.accept_notification(NotificationInput::new("app", "first", "body"), 1_000);
    let first = notifications_fingerprint(&app);
    assert_ne!(empty, first);
    let mut replacement = NotificationInput::new("app", "first", "changed body");
    replacement.replaces_id = accepted.id;
    app.accept_notification(replacement, 1_100);
    let replaced = notifications_fingerprint(&app);
    assert_ne!(first, replaced);
    app.centre_visible = true;
    assert_ne!(replaced, notifications_fingerprint(&app));
    let _ = fs::remove_dir_all(&dir);
}

fn host_paths_at(dir: &Path) -> Paths {
    Paths::resolve(
        &tinshell_paths::MapEnv::new()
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
    .unwrap()
}

fn empty_host_state(paths: &Paths) -> HostState {
    HostState {
        paths: paths.clone(),
        instance: "testhost".to_string(),
        set: vec!["promptd".to_string()],
        resident: true,
        services: BTreeMap::new(),
        window_bridges: BTreeMap::new(),
        frame_runs: Vec::new(),
        wayland_connected: false,
        outputs: Vec::new(),
        claim_retry_at: None,
        restoring_lazy: false,
        shutdown_requested: false,
        quit: false,
        wake: None,
    }
}

fn invoke_ipc(
    runtime: &mut Runtime,
    state: &mut HostState,
    lazy: &mut LazyHost<HostState>,
    argv: &[&str],
) -> Reply {
    let socket = state.paths.instance_socket_path(&state.instance);
    let argv: Vec<String> = argv.iter().map(|token| (*token).to_string()).collect();
    let client = std::thread::spawn(move || {
        let request = Request::new(7, Call::Invoke { argv });
        tinshell_ipc::send_request(&socket, &request).unwrap().reply
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut handled = false;
    while !handled && Instant::now() < deadline {
        for event in runtime.poll(Some(Duration::from_millis(50))).unwrap() {
            if let RuntimeEvent::Ipc(ipc) = event {
                handle_ipc(state, lazy, ipc);
                handled = true;
            }
        }
    }
    assert!(handled, "ipc request did not arrive");
    client.join().unwrap()
}

#[test]
fn debug_frames_command_reports_usage_and_missing_window_over_ipc() {
    let dir = PathBuf::from("/tmp").join(format!("tsh-df-err-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let mut state = empty_host_state(&paths);
    let mut lazy = LazyHost::new();
    let socket = paths.instance_socket_path("testhost");
    let mut runtime = Runtime::new().unwrap();
    runtime.attach_ipc(&socket).unwrap();

    assert_eq!(
        invoke_ipc(
            &mut runtime,
            &mut state,
            &mut lazy,
            &["testhost", "debug", "frames", "nope"]
        ),
        Reply::error(
            ErrorKind::Usage,
            "usage: debug frames [seconds] [window-label-prefix]"
        )
    );
    assert_eq!(
        invoke_ipc(
            &mut runtime,
            &mut state,
            &mut lazy,
            &["testhost", "debug", "frames", "1", "dock"]
        ),
        Reply::error(
            ErrorKind::Unavailable,
            "no mapped window whose label starts with \"dock\""
        )
    );
    assert_eq!(
        invoke_ipc(
            &mut runtime,
            &mut state,
            &mut lazy,
            &["testhost", "debug", "frames"]
        ),
        Reply::error(ErrorKind::Unavailable, "no mapped window to measure")
    );
    assert!(state.frame_runs.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

struct FrameTestPresenter {
    next: u32,
}

impl tinshell_app::WindowPresenter for FrameTestPresenter {
    fn create_window(
        &mut self,
        _spec: tinshell_window::WindowSpec,
        _scale: i32,
    ) -> Result<WindowId, tinshell_app::HostError> {
        self.next += 1;
        Ok(WindowId(self.next))
    }

    fn present(
        &mut self,
        _window: WindowId,
        _surface: &ImageSurface,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_input_region(
        &mut self,
        _window: WindowId,
        _region: &tinshell_window::InputRegion,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_keyboard_mode(
        &mut self,
        _window: WindowId,
        _mode: tinshell_window::KeyboardInteractivity,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_visible(
        &mut self,
        _window: WindowId,
        _visible: bool,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn destroy_window(&mut self, _window: WindowId) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }
}

struct FrameTestApp {
    rendered: usize,
}

impl WindowApplication for FrameTestApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let spec = tinshell_window::WindowSpec::layer(
            tinshell_window::LayerSurfaceSpec::new("dock-pill", tinshell_window::Layer::Bottom)
                .size(
                    tinshell_window::SurfaceDimension::Px(120),
                    tinshell_window::SurfaceDimension::Px(32),
                ),
        );
        vec![WindowBinding::new("pill", spec)]
    }

    fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

    fn render_window(
        &mut self,
        _key: &str,
        width: u32,
        height: u32,
        _scale: f64,
    ) -> Result<ImageSurface, String> {
        self.rendered += 1;
        ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
            .map_err(|error| error.to_string())
    }
}

#[test]
fn debug_frames_command_measures_writes_tsv_and_replies_fields_over_ipc() {
    let dir = PathBuf::from("/tmp").join(format!("tsh-df-run-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let mut state = empty_host_state(&paths);

    let mut presenter = FrameTestPresenter { next: 0 };
    let mut app = FrameTestApp { rendered: 0 };
    let mut bridge = WindowBridge::new(1.0);
    bridge.sync(&mut presenter, &app).unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut app,
            &WindowEvent::Configure {
                window: WindowId(1),
                width: 120,
                height: 32,
            },
        )
        .unwrap();
    state.window_bridges.insert("dock".to_string(), bridge);

    let mut lazy = LazyHost::new();
    let socket = paths.instance_socket_path("testhost");
    let mut runtime = Runtime::new().unwrap();
    runtime.attach_ipc(&socket).unwrap();
    let client_socket = socket.clone();
    let client = std::thread::spawn(move || {
        let request = Request::new(
            11,
            Call::Invoke {
                argv: vec![
                    "testhost".to_string(),
                    "debug".to_string(),
                    "frames".to_string(),
                    "1".to_string(),
                    "dock".to_string(),
                ],
            },
        );
        tinshell_ipc::send_request(&client_socket, &request)
            .unwrap()
            .reply
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut handled = false;
    while !handled && Instant::now() < deadline {
        for event in runtime.poll(Some(Duration::from_millis(50))).unwrap() {
            if let RuntimeEvent::Ipc(ipc) = event {
                handle_ipc(&mut state, &mut lazy, ipc);
                handled = true;
            }
        }
    }
    assert!(handled, "debug frames request did not arrive");
    assert_eq!(state.frame_runs.len(), 1);
    assert_eq!(state.frame_runs[0].target.label, "dock-pill");
    assert_eq!(state.frame_runs[0].seconds, 1);

    let now = Instant::now();
    let run = &mut state.frame_runs[0];
    run.started = now - Duration::from_secs(2);
    let base = run.started;
    run.recorder.record(base + Duration::from_millis(10));
    run.recorder.record(base + Duration::from_millis(30));
    run.recorder.record(base + Duration::from_millis(60));
    finish_frame_runs(&mut state, Instant::now());
    assert!(state.frame_runs.is_empty());

    let reply = client.join().unwrap();
    let Reply::Text { text } = reply else {
        panic!("expected frame report text, got {reply:?}");
    };
    assert!(
        text.starts_with("window: dock-pill\nframes: 2 over "),
        "{text}"
    );
    assert!(text.contains("fps sustained"), "{text}");
    assert!(
        text.contains("intervals (ms): mean 25.0  p50 30.0  p95 30.0  worst 30.0  best 20.0"),
        "{text}"
    );
    assert!(
        text.contains("missed deadlines: 1 past 1.5x60Hz, 0 past 1.5x30Hz"),
        "{text}"
    );
    assert!(text.contains("logged to "), "{text}");

    let tsv_path = paths.state_dir.join("frame-runs.tsv");
    assert_eq!(
        tsv_path,
        dir.join("state/tinshell/frame-runs.tsv"),
        "dev frame log belongs under isolated state"
    );
    let tsv = fs::read_to_string(&tsv_path).unwrap();
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines.len(), 2, "{tsv}");
    assert_eq!(lines[0], frame_log::RESULTS_HEADER);
    let columns: Vec<&str> = lines[1].split('\t').collect();
    assert_eq!(columns.len(), 11, "{tsv}");
    assert_eq!(columns[1], "dock-pill");
    assert_eq!(columns[2], "1");
    assert_eq!(columns[3], "2");
    assert_eq!(columns[5], "25.0");
    assert_eq!(columns[6], "30.0");
    assert_eq!(columns[7], "30.0");
    assert_eq!(columns[8], "30.0");
    assert_eq!(columns[9], "1");
    assert_eq!(columns[10], "0");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn crash_wrapper_preserves_extra_argv() {
    let command = crash_wrapper_command(
        Path::new("/tmp/crash.log"),
        Path::new("/tmp/tinshell-host"),
        &["notes".to_string()],
        "notes",
        &["open".to_string(), "a b.md".to_string()],
    );
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(args.contains(&"internal-serve".to_string()));
    assert!(args.contains(&"a b.md".to_string()));
}

struct FingerprintWindows {
    fingerprints: Vec<(&'static str, u64)>,
}

impl WindowApplication for FingerprintWindows {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        ["pill", "menu", "corner"]
            .into_iter()
            .map(|key| {
                let spec = tinshell_window::WindowSpec::layer(
                    tinshell_window::LayerSurfaceSpec::new(key, tinshell_window::Layer::Bottom)
                        .size(
                            tinshell_window::SurfaceDimension::Px(120),
                            tinshell_window::SurfaceDimension::Px(32),
                        ),
                );
                WindowBinding::new(key, spec)
            })
            .collect()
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

type RecordedDrag = (WindowId, u32, Vec<String>, Option<String>, (i32, i32));

#[derive(Default)]
struct RecordingPresenter {
    next: u32,
    presented: Vec<WindowId>,
    cursors: Vec<(WindowId, CursorRole)>,
    drag_starts: Vec<RecordedDrag>,
    fail_drag: bool,
}

impl tinshell_app::WindowPresenter for RecordingPresenter {
    fn create_window(
        &mut self,
        _spec: tinshell_window::WindowSpec,
        _scale: i32,
    ) -> Result<WindowId, tinshell_app::HostError> {
        self.next += 1;
        Ok(WindowId(self.next))
    }

    fn present(
        &mut self,
        window: WindowId,
        _surface: &ImageSurface,
    ) -> Result<(), tinshell_app::HostError> {
        self.presented.push(window);
        Ok(())
    }

    fn set_input_region(
        &mut self,
        _window: WindowId,
        _region: &tinshell_window::InputRegion,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_keyboard_mode(
        &mut self,
        _window: WindowId,
        _mode: tinshell_window::KeyboardInteractivity,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_visible(
        &mut self,
        _window: WindowId,
        _visible: bool,
    ) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn destroy_window(&mut self, _window: WindowId) -> Result<(), tinshell_app::HostError> {
        Ok(())
    }

    fn set_pointer_cursor(
        &mut self,
        window: WindowId,
        role: CursorRole,
    ) -> Result<(), tinshell_app::HostError> {
        self.cursors.push((window, role));
        Ok(())
    }

    fn start_drag(
        &mut self,
        origin: WindowId,
        serial: u32,
        paths: &[String],
        text: Option<&str>,
        icon: &ImageSurface,
    ) -> Result<(), tinshell_app::HostError> {
        self.drag_starts.push((
            origin,
            serial,
            paths.to_vec(),
            text.map(str::to_string),
            (icon.width(), icon.height()),
        ));
        if self.fail_drag {
            return Err(tinshell_app::HostError::Protocol(
                "drag refused".to_string(),
            ));
        }
        Ok(())
    }
}

#[test]
fn window_fingerprints_mark_only_changed_surfaces_for_render() {
    let service = Service::new(
        FingerprintWindows {
            fingerprints: vec![("pill", 1), ("menu", 2), ("corner", 3)],
        },
        tinshell_app::CommandRegistry::new("demo"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new_windowed(service)
        .on_window_fingerprints(|app: &FingerprintWindows| app.fingerprints.clone());
    boxed.poll();
    let mut initial = boxed.take_dirty_windows().unwrap();
    initial.sort();
    assert_eq!(initial, vec!["corner", "menu", "pill"]);
    boxed.poll();
    assert!(boxed.take_dirty_windows().unwrap().is_empty());

    boxed.service.state.fingerprints[0].1 += 1;
    boxed.poll();
    assert_eq!(boxed.take_dirty_windows().unwrap(), vec!["pill"]);
    boxed.poll();
    assert!(boxed.take_dirty_windows().unwrap().is_empty());

    boxed.service.state.fingerprints[1].1 += 1;
    boxed.poll();
    assert_eq!(boxed.take_dirty_windows().unwrap(), vec!["menu"]);

    let mut app = FingerprintWindows {
        fingerprints: vec![("pill", 1), ("menu", 2), ("corner", 3)],
    };
    let mut bridge = WindowBridge::new(1.0);
    let mut presenter = RecordingPresenter::default();
    bridge.sync(&mut presenter, &app).unwrap();
    for key in ["pill", "menu", "corner"] {
        let window = bridge.window_id(key).unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window,
                    width: 120,
                    height: 32,
                },
            )
            .unwrap();
    }
    bridge.present_dirty(&mut presenter, &mut app).unwrap();
    assert_eq!(presenter.presented.len(), 3);
    presenter.presented.clear();
    let pill = bridge.window_id("pill").unwrap();
    bridge.mark_window_dirty(pill);
    bridge.present_dirty(&mut presenter, &mut app).unwrap();
    assert_eq!(presenter.presented, vec![pill]);
    presenter.presented.clear();
    assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
    assert!(presenter.presented.is_empty());
}

struct CursorTestApp;

impl WindowApplication for CursorTestApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let spec = tinshell_window::WindowSpec::layer(
            tinshell_window::LayerSurfaceSpec::new("main", tinshell_window::Layer::Top).size(
                tinshell_window::SurfaceDimension::Px(120),
                tinshell_window::SurfaceDimension::Px(64),
            ),
        );
        vec![WindowBinding::new("main", spec)]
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

    fn pointer_cursor(&self, _key: &str, x: f64, _y: f64) -> CursorRole {
        if x >= 40.0 {
            CursorRole::EwResize
        } else {
            CursorRole::Default
        }
    }
}

struct DragTestApp {
    request: Option<DragStartRequest>,
    failed_starts: usize,
}

impl WindowApplication for DragTestApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let spec = tinshell_window::WindowSpec::layer(
            tinshell_window::LayerSurfaceSpec::new("main", tinshell_window::Layer::Top).size(
                tinshell_window::SurfaceDimension::Px(120),
                tinshell_window::SurfaceDimension::Px(64),
            ),
        );
        vec![WindowBinding::new("main", spec)]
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

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.request.take()
    }

    fn drag_start_failed(&mut self) {
        self.failed_starts += 1;
    }
}

#[test]
fn host_service_forwards_drag_start_through_bridge() {
    use tinshell_app::{InputSource, PointerKind};

    let icon = ImageSurface::create(cairo::Format::ARgb32, 42, 42).unwrap();
    let service = Service::new(
        DragTestApp {
            request: Some(DragStartRequest {
                serial: 17,
                paths: vec!["/tmp/a".into(), "/tmp/b".into()],
                text: Some("shared text".into()),
                icon,
            }),
            failed_starts: 0,
        },
        tinshell_app::CommandRegistry::new("drag"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new_windowed(service);
    let mut presenter = RecordingPresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    let mut window_app = ServiceWindowApp {
        service: &mut boxed,
    };
    bridge.sync(&mut presenter, &window_app).unwrap();
    let id = bridge.window_id("main").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut window_app,
            &WindowEvent::Pointer {
                window: id,
                kind: PointerKind::Motion,
                source: InputSource::Pointer,
                x: 10.0,
                y: 10.0,
                modifiers: Default::default(),
                serial: None,
            },
        )
        .unwrap();
    assert_eq!(
        presenter.drag_starts,
        vec![(
            id,
            17,
            vec!["/tmp/a".to_string(), "/tmp/b".to_string()],
            Some("shared text".to_string()),
            (42, 42),
        )]
    );
}

#[test]
fn host_service_forwards_drag_start_failure_through_bridge() {
    use tinshell_app::{InputSource, PointerKind};

    let icon = ImageSurface::create(cairo::Format::ARgb32, 42, 42).unwrap();
    let service = Service::new(
        DragTestApp {
            request: Some(DragStartRequest {
                serial: 23,
                paths: vec!["/tmp/a".into()],
                text: None,
                icon,
            }),
            failed_starts: 0,
        },
        tinshell_app::CommandRegistry::new("drag"),
    )
    .unwrap();
    let mut boxed = HostServiceBox::new_windowed(service);
    let mut presenter = RecordingPresenter {
        fail_drag: true,
        ..Default::default()
    };
    let mut bridge = WindowBridge::new(1.0);
    let mut window_app = ServiceWindowApp {
        service: &mut boxed,
    };
    bridge.sync(&mut presenter, &window_app).unwrap();
    let id = bridge.window_id("main").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut window_app,
            &WindowEvent::Pointer {
                window: id,
                kind: PointerKind::Motion,
                source: InputSource::Pointer,
                x: 10.0,
                y: 10.0,
                modifiers: Default::default(),
                serial: None,
            },
        )
        .unwrap();
    assert_eq!(boxed.service.state.failed_starts, 1);
}

#[test]
fn host_service_forwards_pointer_cursor_through_bridge() {
    use tinshell_app::{InputSource, PointerKind};

    let service =
        Service::new(CursorTestApp, tinshell_app::CommandRegistry::new("cursor")).unwrap();
    let mut boxed = HostServiceBox::new_windowed(service);
    assert_eq!(
        boxed.pointer_cursor("main", 50.0, 10.0),
        CursorRole::EwResize
    );
    assert_eq!(boxed.pointer_cursor("main", 5.0, 10.0), CursorRole::Default);

    let mut presenter = RecordingPresenter::default();
    let mut bridge = WindowBridge::new(1.0);
    let mut window_app = ServiceWindowApp {
        service: &mut boxed,
    };
    bridge.sync(&mut presenter, &window_app).unwrap();
    let id = bridge.window_id("main").unwrap();
    bridge
        .handle_event(
            &mut presenter,
            &mut window_app,
            &WindowEvent::Pointer {
                window: id,
                kind: PointerKind::Motion,
                source: InputSource::Pointer,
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
            &mut window_app,
            &WindowEvent::Pointer {
                window: id,
                kind: PointerKind::Motion,
                source: InputSource::Pointer,
                x: 5.0,
                y: 10.0,
                modifiers: Default::default(),
                serial: None,
            },
        )
        .unwrap();
    assert_eq!(presenter.cursors.last(), Some(&(id, CursorRole::Default)));
    bridge
        .handle_event(
            &mut presenter,
            &mut window_app,
            &WindowEvent::Pointer {
                window: id,
                kind: PointerKind::Leave,
                source: InputSource::Pointer,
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
fn restart_targets_prefer_shell_and_keep_live_order() {
    let shell = LiveInstance {
        name: "shell".to_string(),
        namespaces: vec!["dock".to_string()],
    };
    let dock = LiveInstance {
        name: "dock".to_string(),
        namespaces: vec!["dock".to_string()],
    };
    let live = vec![dock.clone(), shell];
    assert_eq!(restart_targets(&live, None), vec!["shell".to_string()]);
    assert_eq!(
        restart_targets(&live, Some("dock")),
        vec!["dock".to_string()]
    );
    let others = vec![
        LiveInstance {
            name: "alpha".to_string(),
            namespaces: Vec::new(),
        },
        dock,
    ];
    assert_eq!(
        restart_targets(&others, None),
        vec!["alpha".to_string(), "dock".to_string()]
    );
}

#[test]
fn restart_units_run_in_order_and_keep_going_after_failure() {
    let targets = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let mut seen = Vec::new();
    let rc = restart_units(&targets, |target| {
        seen.push(target.to_string());
        match target {
            "b" => Err("systemctl: timed out".to_string()),
            _ => Ok(()),
        }
    });
    assert_eq!(rc, 1);
    assert_eq!(seen, vec!["a", "b", "c"]);
    assert_eq!(restart_units(&targets, |_| Ok(())), 0);
}

#[test]
fn restart_shuts_down_live_targets_before_restarting() {
    let targets = vec!["shell".to_string(), "extra".to_string()];
    let mut requested = Vec::new();
    let mut probes = 0u32;
    shutdown_live_targets_with(
        &targets,
        |target| {
            requested.push(target.to_string());
            target == "shell"
        },
        |target| {
            probes += 1;
            target == "shell" && probes >= 3
        },
        Duration::from_millis(200),
    );
    assert_eq!(requested, vec!["shell", "extra"]);
    assert_eq!(probes, 3);

    let mut limited = 0u32;
    shutdown_live_targets_with(
        &targets,
        |_| true,
        |_| {
            limited += 1;
            false
        },
        Duration::ZERO,
    );
    assert_eq!(limited, 2);
}

#[test]
fn restart_uses_user_systemctl_restart_with_twenty_second_timeout() {
    assert_eq!(SYSTEMCTL_USER_RESTART, ["--user", "restart"]);
    assert_eq!(RESTART_TIMEOUT, Duration::from_secs(20));
    assert_eq!(RESTART_RESET_TIMEOUT, Duration::from_secs(5));
    assert_eq!(
        systemd::reset_failed_args("shell"),
        vec!["--user", "reset-failed", "tinshell-shell.service"]
    );
}

#[test]
fn restart_targets_fall_back_to_production_shell_when_none_are_live() {
    assert_eq!(
        default_restart_targets(&[], None, true),
        vec!["shell".to_string()]
    );
    assert!(default_restart_targets(&[], None, false).is_empty());
}

#[test]
fn restart_lock_serializes_overlapping_invocations() {
    let dir =
        std::env::temp_dir().join(format!("tinshell-restart-lock-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let path = restart_lock_path(&dir, Deployment::Production);
    assert_eq!(path.file_name().unwrap(), "restart-shell.lock");
    let first = try_lock_restart(&path).unwrap().unwrap();
    assert!(try_lock_restart(&path).unwrap().is_none());
    drop(first);
    assert!(try_lock_restart(&path).unwrap().is_some());
    let dev = restart_lock_path(&dir, Deployment::Development);
    assert_eq!(dev.file_name().unwrap(), "v2-restart-shell.lock");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn restart_skip_warm_marker_is_single_use_and_expires() {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-restart-skip-warm-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let path = restart_skip_warm_path(&dir, Deployment::Production);
    let dev = restart_skip_warm_path(&dir, Deployment::Development);
    assert_eq!(path.file_name().unwrap(), "restart-skip-warm");
    assert_eq!(dev.file_name().unwrap(), "v2-restart-skip-warm");
    assert!(!consume_restart_skip_warm(&path));
    assert!(mark_restart_skip_warm(&path));
    assert!(consume_restart_skip_warm(&path));
    assert!(!path.exists());
    assert!(!consume_restart_skip_warm(&path));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let expired = now.saturating_sub(RESTART_SKIP_WARM_TTL_SECS + 1);
    fs::write(&path, format!("{expired}\n")).unwrap();
    assert!(!consume_restart_skip_warm(&path));
    assert!(!path.exists());
    assert!(fresh_restart_skip_warm(100, 100));
    assert!(fresh_restart_skip_warm(
        100,
        100 + RESTART_SKIP_WARM_TTL_SECS
    ));
    assert!(!fresh_restart_skip_warm(
        100,
        101 + RESTART_SKIP_WARM_TTL_SECS
    ));
    assert!(!fresh_restart_skip_warm(100, 99));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn restart_waits_for_boot_to_consume_skip_warm_marker() {
    let dir =
        std::env::temp_dir().join(format!("tinshell-restart-wait-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let path = restart_skip_warm_path(&dir, Deployment::Production);
    assert!(mark_restart_skip_warm(&path));
    let remover = path.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        let _ = fs::remove_file(remover);
    });
    let started = Instant::now();
    wait_restart_skip_warm_consumed(&path, Duration::from_millis(500));
    handle.join().unwrap();
    assert!(!path.exists());
    assert!(started.elapsed() < Duration::from_millis(500));
    let _ = fs::remove_dir_all(&dir);
}

struct RecordingService {
    name: &'static str,
    log: Rc<std::cell::RefCell<Vec<String>>>,
}

impl HostService for RecordingService {
    fn namespaces(&self) -> Vec<String> {
        vec![self.name.to_string()]
    }
    fn has_route(&self, _namespace: &str, _path: &[&str]) -> bool {
        false
    }
    fn serve(&mut self, _request: Request, _responder: CommandResponder) {}
    fn poll(&mut self) {}
    fn take_unload_request(&mut self) -> bool {
        false
    }
    fn take_quit_request(&mut self) -> bool {
        false
    }
    fn shutdown(&mut self) {}
    fn output_event(&mut self, event: &OutputEvent) {
        self.log
            .borrow_mut()
            .push(format!("output:{}:{}", self.name, event.output.id.0));
    }
    fn restore_session(&mut self) {
        self.log.borrow_mut().push(format!("restore:{}", self.name));
    }
}

#[test]
fn persistent_restore_waits_for_outputs_and_uses_fixed_order() {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-host-restore-order-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let log = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut state = empty_host_state(&paths);
    state.set = vec![
        "media".into(),
        "annotate".into(),
        "files".into(),
        "notes".into(),
    ];
    for app in ["media", "annotate", "files", "notes"] {
        state.services.insert(
            app.to_string(),
            Box::new(RecordingService {
                name: app,
                log: Rc::clone(&log),
            }),
        );
    }
    assert!(
        !log.borrow()
            .iter()
            .any(|entry| entry.starts_with("output:"))
    );
    state.outputs.push(OutputInfo {
        id: tinshell_app::OutputId(1),
        mode_width: 1920,
        mode_height: 1080,
        scale: 1,
        ..OutputInfo::default()
    });
    state.send_outputs_to("notes");
    state.restore_explicit_persistent();
    let recorded = log.borrow().clone();
    let note_output = recorded
        .iter()
        .position(|entry| entry == "output:notes:1")
        .unwrap();
    let first_restore = recorded
        .iter()
        .position(|entry| entry.starts_with("restore:"))
        .unwrap();
    assert!(note_output < first_restore);
    let order: Vec<&str> = recorded
        .iter()
        .filter_map(|entry| entry.strip_prefix("restore:"))
        .collect();
    assert_eq!(order, vec!["notes", "files", "annotate", "media"]);
    assert_eq!(
        persistent_restore_order(&state.set),
        vec!["notes", "files", "annotate", "media"]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn on_demand_files_lazy_mount_skips_restore_while_restore_pass_restores_saved_window() {
    use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession};

    let dir = std::env::temp_dir().join(format!(
        "tinshell-host-files-lazy-restore-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let folder = dir.join("folder");
    fs::create_dir_all(&folder).unwrap();
    let paths = host_paths_at(&dir);
    let geometry = WindowGeometry {
        x: 100.0,
        y: 100.0,
        w: 620.0,
        h: 390.0,
        workspace_id: Some(2.0),
        workspace_name: Some("2".into()),
        output_name: None,
        output_description: None,
    };
    let record = WindowRecord::new("files-1", "files-1", geometry).with_state(json!({
        "path": folder.to_string_lossy().into_owned()
    }));
    assert!(FilesState::for_paths(&paths).set_session(&WindowSession {
        windows: vec![record],
        active: Some("files-1".into()),
    }));
    let mut state = empty_host_state(&paths);
    state.restoring_lazy = false;
    mount_lazy_files(&mut state).unwrap();
    assert!(
        state
            .services
            .get("files")
            .unwrap()
            .window_bindings()
            .is_empty(),
        "on-demand launcher mount does not restore saved windows"
    );
    unmount_lazy_files(&mut state);
    state.restoring_lazy = true;
    mount_lazy_files(&mut state).unwrap();
    let bindings = state.services.get("files").unwrap().window_bindings();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].key, "files-1");
    unmount_lazy_files(&mut state);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persistent_restore_predicates_read_durable_app_state() {
    use serde_json::json;
    use tinshell_annotate::{AnnotateState, AnnotateWindowPayload};
    use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession};
    use tinshell_media::{MediaState, MediaWindowMode, MediaWindowPayload, MediaZoomPayload};

    let dir = std::env::temp_dir().join(format!(
        "tinshell-host-restore-predicates-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let state = empty_host_state(&paths);
    assert!(!files_restore_wanted(&state));
    assert!(!annotate_restore_wanted(&state));
    assert!(!media_restore_wanted(&state));

    let folder = dir.join("folder");
    fs::create_dir_all(&folder).unwrap();
    let image = dir.join("image.png");
    fs::write(&image, b"x").unwrap();
    let session = |key: &str, payload| WindowSession {
        windows: vec![
            WindowRecord::new(key, key, WindowGeometry::new(10.0, 20.0, 400.0, 300.0))
                .with_state(payload),
        ],
        active: Some(key.to_string()),
    };

    let files = session(
        "files-1",
        json!({"path": folder.to_string_lossy().into_owned()}),
    );
    assert!(FilesState::for_paths(&paths).set_session(&files));
    assert!(files_restore_wanted(&state));

    let annotate_payload = AnnotateWindowPayload {
        source_path: Some(image.to_string_lossy().into_owned()),
        ..AnnotateWindowPayload::default()
    };
    assert!(
        AnnotateState::for_paths(&paths)
            .set_windows(&session("annotate-1", annotate_payload.to_value()))
    );
    assert!(annotate_restore_wanted(&state));

    let media_payload = MediaWindowPayload {
        mode: MediaWindowMode::Viewer,
        path: String::new(),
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
        width: 400.0,
        height: 300.0,
    };
    assert!(
        MediaState::for_paths(&paths).set_session(&session("media-1", media_payload.to_value()))
    );
    assert!(media_restore_wanted(&state));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn on_demand_media_lazy_mount_skips_restore_and_maps_an_empty_window_promptly() {
    use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession};
    use tinshell_media::{MediaWindowMode, MediaWindowPayload, MediaZoomPayload};

    let dir = std::env::temp_dir().join(format!(
        "tinshell-host-media-lazy-restore-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let saved = dir.join("saved.png");
    fs::write(&saved, b"saved viewer file").unwrap();
    let payload = MediaWindowPayload {
        mode: MediaWindowMode::Viewer,
        path: saved.to_string_lossy().into_owned(),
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
        width: 400.0,
        height: 300.0,
    };
    let saved_audio = dir.join("saved.mp3");
    fs::write(&saved_audio, b"saved transport file").unwrap();
    let transport_payload = MediaWindowPayload {
        mode: MediaWindowMode::Transport,
        path: saved_audio.to_string_lossy().into_owned(),
        ring_path: None,
        ring_index: -1,
        playlist: vec![saved_audio.to_string_lossy().into_owned()],
        playlist_pos: 0,
        volume: 100.0,
        muted: false,
        speed: 1.0,
        zoom: MediaZoomPayload::Fit,
        animation_frame: None,
        time_pos: Some(4.0),
        paused: true,
        width: 400.0,
        height: 300.0,
    };
    let viewer_record = WindowRecord::new(
        "media-7",
        "media-7",
        WindowGeometry::new(10.0, 20.0, 400.0, 300.0),
    )
    .with_state(payload.to_value());
    let transport_record = WindowRecord::new(
        "media-8",
        "media-8",
        WindowGeometry::new(60.0, 80.0, 400.0, 300.0),
    )
    .with_state(transport_payload.to_value());
    assert!(MediaState::for_paths(&paths).set_session(&WindowSession {
        windows: vec![viewer_record, transport_record],
        active: Some("media-7".into()),
    }));

    let mut state = empty_host_state(&paths);
    let mut lazy = LazyHost::new();
    register_lazy_apps(&mut lazy, &[]);
    let socket = paths.instance_socket_path("testhost");
    let mut runtime = Runtime::new().unwrap();
    runtime.attach_ipc(&socket).unwrap();

    let started = Instant::now();
    let reply = invoke_ipc(&mut runtime, &mut state, &mut lazy, &["media", "new"]);
    let command_elapsed = started.elapsed();
    assert_eq!(reply, Reply::text("ok"));
    assert!(
        command_elapsed < Duration::from_secs(2),
        "media new on demand must not wait on saved restore: {command_elapsed:?}"
    );
    let bindings = state.services.get("media").unwrap().window_bindings();
    assert_eq!(bindings.len(), 1, "on-demand mount replays no saved window");
    assert_eq!(bindings[0].key, "media-1");
    let session = MediaState::for_paths(&paths).session();
    assert_eq!(session.windows.len(), 2);
    assert_eq!(session.windows[0].key, "media-7");
    assert_eq!(session.windows[1].key, "media-8");

    let started = Instant::now();
    let surface = state
        .services
        .get_mut("media")
        .unwrap()
        .render_window("media-1", 670, 380, 1.0)
        .unwrap();
    let render_elapsed = started.elapsed();
    assert_eq!((surface.width(), surface.height()), (670, 380));
    assert!(
        render_elapsed < Duration::from_secs(2),
        "empty media first frame must render without backend or restore waits: {render_elapsed:?}"
    );
    state.services.get_mut("media").unwrap().shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn media_clock_is_seeded_before_first_window_tracking() {
    struct CountingHypr {
        clients_calls: Rc<Cell<usize>>,
    }
    impl tinshell_app::HyprlandBridge for CountingHypr {
        fn eval(&mut self, _code: &str) -> Result<(), String> {
            Ok(())
        }
        fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
            self.clients_calls.set(self.clients_calls.get() + 1);
            Ok(Vec::new())
        }
        fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
            Ok(())
        }
    }

    let dir =
        std::env::temp_dir().join(format!("tinshell-host-media-clock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let env = AppEnv {
        identity: AppIdentity::development("media", "media"),
        paths: paths.clone(),
    };
    let mut app = MediaApp::mount_with_factory(
        env,
        &[],
        Box::new(|| Box::new(tinshell_media::SimulatedBackend::new(None))),
    )
    .unwrap();
    let calls = Rc::new(Cell::new(0));
    app.set_hyprland(Box::new(CountingHypr {
        clients_calls: Rc::clone(&calls),
    }));
    let clock = Runtime::new().unwrap();
    while clock.now_ms() < 300 {
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(clock);
    let mut service = build_media_service(app).unwrap();
    let seeded = service.runtime.now_ms() as f64;
    assert!((service.state.now_ms - seeded).abs() < 100.0);
    service.state.new_surface_deferred(None).unwrap();
    let tick_now = service.runtime.now_ms() as f64;
    service.state.tick(tick_now);
    assert_eq!(
        calls.get(),
        0,
        "first empty window must not query Hyprland on its creation tick"
    );
    let later = service.state.now_ms + 250.0;
    service.state.tick(later);
    assert!(
        calls.get() > 0,
        "placement poll still runs once its deadline elapses"
    );
    service.state.unmount_lazy();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn command_callback_receives_the_current_runtime_clock() {
    struct ClockApp;
    fn clock_ping(_app: &mut ClockApp, _args: &[String]) -> Reply {
        Reply::text("pong")
    }

    let dir = std::env::temp_dir().join(format!(
        "tinshell-host-command-clock-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = host_paths_at(&dir);
    let mut registry = tinshell_app::CommandRegistry::new("clock");
    registry.register(&["ping"], clock_ping);
    let service = Service::new(ClockApp, registry).unwrap();
    let seen = Rc::new(Cell::new(0u64));
    let stamp = Rc::clone(&seen);
    let boxed = HostServiceBox::new(service).on_command(move |_app, now_ms| {
        stamp.set(now_ms);
    });
    let mut state = empty_host_state(&paths);
    state
        .services
        .insert("clock".to_string(), boxed.into_host());
    let mut lazy = LazyHost::new();
    let mut runtime = Runtime::new().unwrap();
    let socket = paths.instance_socket_path("testhost");
    runtime.attach_ipc(&socket).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let call_start = runtime.now_ms();
    let reply = invoke_ipc(&mut runtime, &mut state, &mut lazy, &["clock", "ping"]);
    let call_end = runtime.now_ms();
    assert_eq!(reply, Reply::text("pong"));
    assert!(
        seen.get() >= call_start && seen.get() <= call_end,
        "callback clock {} outside [{call_start}, {call_end}]",
        seen.get()
    );
    let _ = fs::remove_dir_all(&dir);
}
