use super::*;

pub(super) fn serve_host(
    set: &[String],
    instance: &str,
    extra_argv: &[String],
) -> Result<(), String> {
    let paths = Paths::from_env().map_err(|error| error.to_string())?;
    let resident = has_eager_member(set);
    let mut state = HostState {
        paths: paths.clone(),
        instance: instance.to_string(),
        set: set.to_vec(),
        resident,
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
    };
    let logger = Logger::new("[host]");
    if resident && tinshell_ui::image::warm_gpu_images() {
        logger.log("gpu image warm-up started");
    }
    let mut runtime = Runtime::new().map_err(|error| error.to_string())?;
    state.attach_wake(runtime.control());
    state.wayland_connected = runtime.connect_wayland().is_ok();
    state.outputs = runtime.outputs();
    for app in CANONICAL_ORDER {
        if !state.set.iter().any(|member| member == app) {
            continue;
        }
        let args: &[String] = if LAZY_APPS.contains(app) {
            extra_argv
        } else {
            &[]
        };
        state.mount_app(app, args, false)?;
    }
    state.restore_explicit_persistent();
    let mut lazy = LazyHost::with_restore(
        paths.clone(),
        instance.to_string(),
        std::process::id() as i32,
        instance == "shell",
    );
    if resident {
        register_lazy_apps(&mut lazy, set);
        state.restoring_lazy = true;
        let report = lazy.restore(&mut state);
        state.restoring_lazy = false;
        if !report.loaded.is_empty() {
            logger.log(&format!("restored lazy apps: {}", report.loaded.join(" ")));
        }
        if !report.claim_busy.is_empty() {
            logger.log(&format!(
                "lazy restore waiting for claims: {}",
                report.claim_busy.join(" ")
            ));
            state.claim_retry_at = Some(Instant::now() + Duration::from_millis(250));
        }
        for failed in &report.failed {
            logger.log(&format!(
                "lazy restore failed for '{}': {}",
                failed,
                lazy.last_error().unwrap_or("unknown error")
            ));
        }
        if !report.dropped.is_empty() {
            logger.log(&format!(
                "dropped lazy apps after repeated failures: {}",
                report.dropped.join(" ")
            ));
        }
    }
    let socket_path = paths.instance_socket_path(instance);
    runtime
        .attach_ipc(&socket_path)
        .map_err(|error| error.to_string())?;
    logger.log(&format!("instance '{instance}' hosting: {}", set.join(" ")));
    let result = serve_loop(&mut runtime, &mut state, &mut lazy);
    if state.wayland_connected {
        destroy_windows(&mut runtime, &mut state);
    }
    state.shutdown_all(&mut lazy);
    if result.is_ok() {
        std::thread::sleep(Duration::from_millis(50));
    }
    result
}

pub(super) fn sync_windows(runtime: &mut Runtime, state: &mut HostState) {
    let now = Instant::now();
    let period = if state.frame_runs.is_empty() {
        Duration::ZERO
    } else {
        frame_log::frame_period(&runtime.outputs())
    };
    for run in &mut state.frame_runs {
        if run.frame_period.is_none() {
            run.frame_period = Some(period);
        }
        if run.next_due.is_none_or(|due| now >= due)
            && let Some(bridge) = state.window_bridges.get_mut(&run.target.app)
        {
            bridge.mark_window_dirty(run.target.window);
        }
    }
    let HostState {
        services,
        window_bridges,
        frame_runs,
        ..
    } = state;
    let initial_scale = if services
        .keys()
        .any(|app| !window_bridges.contains_key(app.as_str()))
    {
        tinshell_app::bridge::shared_output_scale(&runtime.outputs())
    } else {
        1.0
    };
    for app in services.keys() {
        if !window_bridges.contains_key(app.as_str()) {
            window_bridges.insert(app.clone(), WindowBridge::new(initial_scale));
        }
    }
    let mut removed = Vec::new();
    let mut presented = Vec::new();
    for (app, bridge) in window_bridges.iter_mut() {
        let Some(service) = services.get_mut(app) else {
            if let Err(error) = bridge.destroy_all(runtime) {
                eprintln!("tinshell-host: window teardown failed for '{app}': {error}");
            }
            removed.push(app.clone());
            continue;
        };
        let dirty_windows = service.take_dirty_windows();
        let redraw = service.take_redraw();
        let mut window_app = ServiceWindowApp {
            service: service.as_mut(),
        };
        if let Err(error) = bridge.sync(runtime, &window_app) {
            eprintln!("tinshell-host: window sync failed for '{app}': {error}");
        }
        if let Some(keys) = dirty_windows {
            for key in keys {
                if let Some(window) = bridge.window_id(&key) {
                    bridge.mark_window_dirty(window);
                }
            }
        } else if redraw {
            bridge.mark_all_dirty();
        }
        let tracked: Vec<WindowId> = frame_runs
            .iter()
            .filter(|run| run.target.app.as_str() == app.as_str())
            .map(|run| run.target.window)
            .collect();
        for window in &tracked {
            let _ = runtime.force_next_frame(*window);
        }
        if bridge.has_dirty() {
            if tracked.is_empty() {
                if let Err(error) = bridge.present_dirty(runtime, &mut window_app) {
                    eprintln!("tinshell-host: window present failed for '{app}': {error}");
                }
            } else {
                let mut presented_here = Vec::new();
                let render_started = Instant::now();
                match bridge.present_dirty_with(runtime, &mut window_app, |id| {
                    presented_here.push((id, render_started, Instant::now()));
                }) {
                    Ok(_) => presented.extend(presented_here),
                    Err(error) => {
                        eprintln!("tinshell-host: window present failed for '{app}': {error}");
                    }
                }
            }
        }
    }
    for app in removed {
        window_bridges.remove(&app);
    }
    for (window, render_started, at) in presented {
        for run in frame_runs
            .iter_mut()
            .filter(|run| run.target.window == window)
        {
            let period = run.frame_period.unwrap_or(period);
            let render_cost = at.saturating_duration_since(render_started);
            run.record_presented(at, period, render_cost);
        }
    }
}

pub(super) fn dispatch_window_event(
    runtime: &mut Runtime,
    state: &mut HostState,
    event: &WindowEvent,
) {
    let HostState {
        services,
        window_bridges,
        ..
    } = state;
    for (app, bridge) in window_bridges.iter_mut() {
        let Some(service) = services.get_mut(app) else {
            continue;
        };
        let mut window_app = ServiceWindowApp {
            service: service.as_mut(),
        };
        match bridge.handle_event(runtime, &mut window_app, event) {
            Ok(true) => break,
            Ok(false) => {}
            Err(error) => {
                eprintln!("tinshell-host: window event failed for '{app}': {error}");
                break;
            }
        }
    }
}

pub(super) fn dispatch_output_event(state: &mut HostState, event: &OutputEvent) {
    if event.change == OutputChange::Removed {
        state.outputs.retain(|output| output.id != event.output.id);
    } else if let Some(existing) = state
        .outputs
        .iter_mut()
        .find(|output| output.id == event.output.id)
    {
        *existing = event.output.clone();
    } else {
        state.outputs.push(event.output.clone());
    }
    for service in state.services.values_mut() {
        service.output_event(event);
    }
    for bridge in state.window_bridges.values_mut() {
        bridge.mark_all_dirty();
    }
}

pub(super) fn destroy_windows(runtime: &mut Runtime, state: &mut HostState) {
    for bridge in state.window_bridges.values_mut() {
        let _ = bridge.destroy_all(runtime);
    }
    state.window_bridges.clear();
}

pub(super) fn serve_loop(
    runtime: &mut Runtime,
    state: &mut HostState,
    lazy: &mut LazyHost<HostState>,
) -> Result<(), String> {
    loop {
        if state.quit {
            return Ok(());
        }
        poll_services(state, lazy, runtime.now_ms());
        if state.wayland_connected {
            sync_windows(runtime, state);
            finish_frame_runs(state, Instant::now());
        }
        if state.quit {
            return Ok(());
        }
        let timeout = state.poll_timeout();
        let events = runtime.poll(timeout).map_err(|error| error.to_string())?;
        for event in events {
            match event {
                RuntimeEvent::Ipc(ipc) => handle_ipc(state, lazy, ipc),
                RuntimeEvent::Window(event) if state.wayland_connected => {
                    dispatch_window_event(runtime, state, &event)
                }
                RuntimeEvent::Output(event) if state.wayland_connected => {
                    dispatch_output_event(state, &event)
                }
                RuntimeEvent::Timer(_)
                | RuntimeEvent::Service(_)
                | RuntimeEvent::Window(_)
                | RuntimeEvent::Output(_) => {}
            }
        }
    }
}

pub(super) fn poll_services(state: &mut HostState, lazy: &mut LazyHost<HostState>, now_ms: u64) {
    let resident = state.resident;
    let dock_owns_process = state.instance == "dock";
    let shutdown_requested = state.shutdown_requested;
    let mut unload_requests = Vec::new();
    let mut quit_requested = false;
    for (name, service) in state.services.iter_mut() {
        service.poll();
        if service.take_unload_request() {
            unload_requests.push(name.clone());
        }
        if service.take_quit_request() && (!resident || dock_owns_process || shutdown_requested) {
            quit_requested = true;
        }
    }
    for name in unload_requests {
        lazy.schedule_unload(&name, now_ms);
    }
    if quit_requested {
        state.quit = true;
    }
    let _ = lazy.poll_unloads(state, now_ms);
    if state
        .claim_retry_at
        .is_some_and(|deadline| Instant::now() >= deadline)
    {
        state.restoring_lazy = true;
        let report = lazy.retry_claim_busy(state);
        state.restoring_lazy = false;
        if report.claim_busy.is_empty() {
            state.claim_retry_at = None;
        } else {
            state.claim_retry_at = Some(Instant::now() + Duration::from_millis(250));
        }
    }
}

pub(super) fn handle_ipc(state: &mut HostState, lazy: &mut LazyHost<HostState>, ipc: IpcRequest) {
    let IpcRequest { request, responder } = ipc;
    if request.version != tinshell_ipc::PROTOCOL_VERSION {
        let _ = responder.respond_reply(Reply::error(
            ErrorKind::Usage,
            format!("unsupported protocol version {}", request.version),
        ));
        return;
    }
    match request.call.clone() {
        Call::Ping => {
            let _ = responder.respond_reply(Reply::text("pong"));
        }
        Call::ListNamespaces => {
            let namespaces = state.namespaces(lazy);
            let _ = responder.respond_reply(Reply::json(json!({"namespaces": namespaces})));
        }
        Call::LazyStatus => {
            let loaded = lazy.loaded_apps();
            let _ = responder.respond_reply(Reply::json(json!({"loaded": loaded})));
        }
        Call::Quit => {
            let _ = responder.respond_reply(Reply::text("ok"));
            if !state.begin_shutdown() {
                state.quit = true;
            }
        }
        Call::Invoke { argv } => {
            handle_invoke(state, lazy, request, &argv, responder);
        }
    }
}

pub(super) fn handle_invoke(
    state: &mut HostState,
    lazy: &mut LazyHost<HostState>,
    request: Request,
    argv: &[String],
    responder: CommandResponder,
) {
    let Some(namespace) = argv.first().map(String::as_str) else {
        let _ = responder.respond_reply(Reply::error(ErrorKind::Usage, "empty command"));
        return;
    };
    if namespace == "media" && state.set.len() == 1 && state.set[0] == "clipboard" {
        let paths = state.paths.clone();
        let instance = state.instance.clone();
        let argv = argv.to_vec();
        std::thread::spawn(move || {
            let reply = forward_media_invoke(&paths, &instance, &argv);
            let _ = responder.respond_reply(reply);
        });
        return;
    }
    let command = argv.get(1).map(String::as_str);
    if namespace == "lazy" {
        if command == Some("status") {
            let _ = responder.respond_reply(Reply::text(lazy.loaded_apps().join(" ")));
        } else {
            let _ = responder.respond_reply(Reply::error(
                ErrorKind::UnknownCommand,
                format!("unknown command '{}' under 'lazy'", command.unwrap_or("")),
            ));
        }
        return;
    }
    if namespace == state.instance
        && !state.app_owns_path(namespace, &["quit"])
        && command == Some("quit")
    {
        let _ = responder.respond_reply(Reply::text("quitting"));
        if !state.begin_shutdown() {
            state.quit = true;
        }
        return;
    }
    if namespace == state.instance
        && command == Some("debug")
        && argv.get(2).map(String::as_str) == Some("build")
        && !state.app_owns_path(namespace, &["debug", "build"])
    {
        let _ = responder.respond_reply(debug_build_reply(state));
        return;
    }
    if namespace == state.instance
        && command == Some("debug")
        && argv.get(2).map(String::as_str) == Some("frames")
        && !state.app_owns_path(namespace, &["debug", "frames"])
    {
        match start_debug_frames(state, &argv[3..], &responder) {
            Ok(()) => {}
            Err(reply) => {
                let _ = responder.respond_reply(reply);
            }
        }
        return;
    }
    if lazy.is_registered(namespace) {
        if command == Some("quit") && argv.len() == 2 {
            let _ = responder.respond_reply(Reply::text("quitting"));
            lazy.unload_now(state, namespace, true);
            return;
        }
        if !lazy.is_loaded(namespace) {
            if !lazy.ensure_loaded(state, namespace) {
                let detail = lazy.last_error().unwrap_or("mount failed").to_string();
                let _ = responder.respond_reply(Reply::error(
                    ErrorKind::Unavailable,
                    format!("failed to load app '{namespace}': {detail}"),
                ));
                return;
            }
        } else {
            let _ = lazy.cancel_unload(namespace);
        }
    }
    if let Some(service) = state.service_for_namespace(namespace) {
        service.serve(request, responder);
        return;
    }
    let _ = responder.respond_reply(Reply::error(
        ErrorKind::UnknownCommand,
        format!("unknown namespace '{namespace}'"),
    ));
}
