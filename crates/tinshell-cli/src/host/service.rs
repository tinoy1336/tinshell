use super::*;

/// Build stamp path: explicit override, XDG cache, then HOME cache.
pub(super) fn build_stamp_path() -> PathBuf {
    if let Ok(value) = std::env::var("TINSHELL_BUILD_STAMP")
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    if let Ok(cache) = std::env::var("XDG_CACHE_HOME")
        && !cache.is_empty()
    {
        return Path::new(&cache).join("tinshell-v2/build-stamp.json");
    }
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join(".cache/tinshell-v2/build-stamp.json")
}

/// Report the running artifact and the recorded source stamp.
pub(super) fn debug_build_reply(state: &HostState) -> Reply {
    let artifact = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let stamp_path = build_stamp_path();
    let stamp = fs::read_to_string(&stamp_path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("fingerprint")
                .and_then(|item| item.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "missing".to_string());
    Reply::text(format!(
        "artifact: {artifact}\nstamp: {stamp}\nstampPath: {}\nset: {}",
        stamp_path.display(),
        state.set.join(",")
    ))
}

/// Forward a clipboard preview dispatch to the instance that serves media.
/// The clipboard island never hosts media itself, so it finds a live media
/// instance, then falls back to the router or a cold-started media host.
pub(super) fn forward_media_invoke(paths: &Paths, self_instance: &str, argv: &[String]) -> Reply {
    let request = Request::new(
        1,
        Call::Invoke {
            argv: argv.to_vec(),
        },
    );
    for holder in live_instances(paths) {
        if holder.name == self_instance || !holder.namespaces.iter().any(|name| name == "media") {
            continue;
        }
        let socket = paths.instance_socket_path(&holder.name);
        if let Ok(response) = tinshell_ipc::send_request(&socket, &request) {
            return response.reply;
        }
    }
    if let Some(route) = bin_path("tinshell-route") {
        let mut command = Command::new(route);
        command
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Ok(output) = command.output() {
            let text = String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_string();
            if !text.is_empty() {
                if text.starts_with('{')
                    && let Ok(value) = serde_json::from_str(&text)
                {
                    return Reply::json(value);
                }
                return Reply::text(text);
            }
        }
    }
    let Some(app) = argv.first().cloned() else {
        return Reply::error(ErrorKind::Usage, "empty command");
    };
    if let Some(host) = bin_path("tinshell-host") {
        let mut command = Command::new(host);
        command
            .args(["start", "--if-absent", "--set", &app])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = command.status();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            for holder in live_instances(paths) {
                if holder.name == self_instance
                    || !holder.namespaces.iter().any(|name| name == &app)
                {
                    continue;
                }
                let socket = paths.instance_socket_path(&holder.name);
                if let Ok(response) = tinshell_ipc::send_request(&socket, &request) {
                    return response.reply;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Reply::error(
        ErrorKind::Unavailable,
        format!("no instance serves '{app}'"),
    )
}

pub(super) fn bump_notifications_dirty(dirty: &Rc<Cell<u64>>) {
    dirty.set(dirty.get().wrapping_add(1));
}

pub(super) fn notifications_service_hooks(dirty: Rc<Cell<u64>>) -> ServiceHooks<NotificationsApp> {
    let poll_dirty = Rc::clone(&dirty);
    let tick_dirty = Rc::clone(&dirty);
    ServiceHooks::new()
        .with_poll(move |app: &mut NotificationsApp| {
            if matches!(app.poll_daemon(0), Ok(true)) {
                bump_notifications_dirty(&poll_dirty);
            }
        })
        .with_deadline(|app: &NotificationsApp| app.next_deadline_ms())
        .with_tick(move |app: &mut NotificationsApp, runtime_now_ms: u64| {
            let expiry_before = app.next_expiry_ms();
            let popups_before = app.popups.visible;
            let centre_before = app.centre_visible;
            app.service_tick_at(runtime_now_ms, tinshell_app::localtime::now_ms());
            if expiry_before != app.next_expiry_ms()
                || popups_before != app.popups.visible
                || centre_before != app.centre_visible
                || app.popups.visible
                || app.centre_visible
            {
                bump_notifications_dirty(&tick_dirty);
            }
        })
}

/// Content fingerprint for the notification windows. Replacing a live entry
/// keeps its id, so the fingerprint folds entry content, the centre visibility
/// and popup membership.
pub(super) fn notifications_fingerprint(app: &NotificationsApp) -> u64 {
    let mut hasher = DefaultHasher::new();
    app.store.next_id().hash(&mut hasher);
    app.next_expiry_ms().hash(&mut hasher);
    app.centre_visible.hash(&mut hasher);
    app.popups.visible.hash(&mut hasher);
    app.popups.card_ids().hash(&mut hasher);
    app.popups.exiting_ids().hash(&mut hasher);
    let mut count = 0u64;
    for entry in app.store.history_iter() {
        count += 1;
        entry.id.hash(&mut hasher);
        entry.live.hash(&mut hasher);
        entry.urgency.hint_byte().hash(&mut hasher);
        entry.app_name.hash(&mut hasher);
        entry.desktop_entry.hash(&mut hasher);
        entry.summary.hash(&mut hasher);
        entry.image.hash(&mut hasher);
        entry.body.hash(&mut hasher);
        entry.time.hash(&mut hasher);
    }
    count.hash(&mut hasher);
    app.popup_surface_width.to_bits().hash(&mut hasher);
    app.popup_surface_height.to_bits().hash(&mut hasher);
    hasher.finish()
}

pub(super) fn identity_for(app: &str, paths: &Paths, instance: &str) -> AppIdentity {
    match paths.deployment {
        Deployment::Production => AppIdentity::production(app),
        Deployment::Development => AppIdentity::development(app, instance),
    }
}

pub(super) fn build_app_service(
    paths: &Paths,
    instance: &str,
    resident: bool,
    app: &str,
    args: &[String],
) -> Result<Box<dyn HostService>, String> {
    let env = AppEnv {
        identity: identity_for(app, paths, instance),
        paths: paths.clone(),
    };
    match app {
        "dock" | "launcher" | "notifications" => {
            build_shell_primary_service(env, app, args, resident)
        }
        "clipboard" | "keyboard" | "promptd" | "portal" | "polkit" => {
            build_shell_session_service(env, app, args, resident)
        }
        "notes" | "files" | "annotate" | "media" => {
            build_persistent_service(env, app, args, resident)
        }
        other => Err(format!("unknown app '{other}'")),
    }
}

fn build_shell_primary_service(
    env: AppEnv,
    app: &str,
    args: &[String],
    resident: bool,
) -> Result<Box<dyn HostService>, String> {
    let _ = args;
    let _ = resident;
    match app {
        "dock" => {
            let app = DockApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &DockApp| app.cached_deadline_ms())
                .on_wake_pending(|app: &DockApp| app.wake_pending())
                .on_wake_attach(|app: &mut DockApp, wake: RuntimeControl| {
                    app.attach_wake_notifier(wake.notifier());
                })
                .on_window_bindings_revision(|app: &DockApp| app.window_bindings_revision())
                .on_window_fingerprints(|app: &DockApp| app.scene_window_fingerprints())
                .on_command(|app: &mut DockApp, _now_ms| app.mark_scene_dirty())
                .on_quit(|app: &mut DockApp| app.quit_requested)
                .on_shutdown_request(|app: &mut DockApp, now_ms| {
                    if app.quit_requested {
                        return false;
                    }
                    app.begin_shutdown(now_ms);
                    true
                })
                .hook_deadline(false);
            Ok(boxed.into_host())
        }
        "launcher" => {
            let app = LauncherApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &LauncherApp| app.next_deadline_ms())
                .on_window_bindings_revision(
                    |app: &LauncherApp| {
                        if app.window.visible { None } else { Some(0) }
                    },
                )
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "notifications" => {
            let mut app = NotificationsApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            let dirty = Rc::new(Cell::new(1u64));
            service.set_hooks(notifications_service_hooks(Rc::clone(&dirty)));
            let fingerprint_revision = Rc::clone(&dirty);
            let bindings_revision = Rc::clone(&dirty);
            let command_revision = Rc::clone(&dirty);
            let boxed = HostServiceBox::new_windowed(service)
                .on_fingerprint(notifications_fingerprint)
                .on_fingerprint_revision(move |_app: &NotificationsApp| fingerprint_revision.get())
                .on_deadline(|app: &NotificationsApp| app.next_deadline_ms())
                .on_wake_attach(|app: &mut NotificationsApp, wake: RuntimeControl| {
                    app.attach_wake(wake);
                })
                .on_window_bindings_revision(move |_app: &NotificationsApp| {
                    Some(bindings_revision.get())
                })
                .on_command(move |_app: &mut NotificationsApp, _now_ms| {
                    bump_notifications_dirty(&command_revision);
                })
                .redraw_at_deadline()
                .on_force_redraw(|app: &NotificationsApp| app.popups.visible);
            Ok(boxed.into_host())
        }
        other => Err(format!("unknown app '{other}'")),
    }
}

fn build_shell_session_service(
    env: AppEnv,
    app: &str,
    args: &[String],
    resident: bool,
) -> Result<Box<dyn HostService>, String> {
    let _ = args;
    let _ = resident;
    match app {
        "clipboard" => {
            let mut app = ClipboardApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            ClipboardApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_wake_attach(|app: &mut ClipboardApp, wake: RuntimeControl| {
                    app.attach_wake_notifier(wake.notifier());
                })
                .on_window_bindings_revision(
                    |app: &ClipboardApp| {
                        if app.picker.visible { None } else { Some(0) }
                    },
                )
                .on_force_redraw(|app: &ClipboardApp| app.picker.visible);
            Ok(boxed.into_host())
        }
        "keyboard" => {
            let mut app = KeyboardApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            KeyboardApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &KeyboardApp| app.next_deadline())
                .on_wake_attach(|app: &mut KeyboardApp, wake: RuntimeControl| {
                    app.attach_wake_notifier(wake.notifier());
                })
                .on_window_bindings_revision(|app: &KeyboardApp| {
                    if app.enabled && app.visible {
                        None
                    } else {
                        Some(0)
                    }
                })
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "promptd" => {
            let app = PromptdApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &PromptdApp| app.backend.next_deadline_ms())
                .on_window_bindings_revision(|app: &PromptdApp| match app.backend.window_state() {
                    Some(state) if state.visible => None,
                    _ => Some(0),
                })
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "portal" => {
            let app = PortalApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_fingerprint(|app: &PortalApp| app.host_fingerprint())
                .on_wake_attach(|app: &mut PortalApp, wake: RuntimeControl| {
                    app.attach_wake(wake);
                })
                .on_window_bindings_revision(|app: &PortalApp| {
                    if app.backend.has_active_handles() {
                        None
                    } else {
                        Some(0)
                    }
                });
            Ok(boxed.into_host())
        }
        "polkit" => {
            let app = PolkitApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &PolkitApp| app.next_deadline_ms())
                .on_window_bindings_revision(|_app: &PolkitApp| Some(0))
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        other => Err(format!("unknown app '{other}'")),
    }
}

fn build_persistent_service(
    env: AppEnv,
    app: &str,
    args: &[String],
    resident: bool,
) -> Result<Box<dyn HostService>, String> {
    let _ = args;
    let _ = resident;
    match app {
        "notes" => {
            let mut app = NotesApp::mount(env, args).map_err(|error| error.to_string())?;
            app.quit_when_empty = !resident;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &NotesApp| app.next_deadline())
                .redraw_at_deadline()
                .on_unload(|app: &mut NotesApp| app.take_unload_request())
                .on_quit(|app: &mut NotesApp| app.take_quit_request())
                .on_restore(|app: &mut NotesApp| {
                    app.cancel_cold_start_default();
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut NotesApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        "files" => {
            let mut app = FilesApp::mount(env, args).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            FilesApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &FilesApp| app.next_deadline_ms())
                .on_fingerprint(|app: &FilesApp| app.render_fingerprint())
                .on_window_bindings_revision(|app: &FilesApp| app.window_bindings_revision())
                .on_unload(|app: &mut FilesApp| app.take_unload_request())
                .on_restore(|app: &mut FilesApp| {
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut FilesApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        "annotate" => {
            let mut app = AnnotateApp::mount(env, args).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            AnnotateApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &AnnotateApp| app.next_deadline_ms())
                .on_fingerprint(|app: &AnnotateApp| app.render_fingerprint())
                .on_unload(|app: &mut AnnotateApp| app.take_unload_request())
                .on_restore(|app: &mut AnnotateApp| {
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut AnnotateApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        "media" => {
            let app = MediaApp::mount(env, args).map_err(|error| error.to_string())?;
            let service = build_media_service(app).map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &MediaApp| app.next_deadline_ms())
                .on_fingerprint(|app: &MediaApp| app.render_fingerprint())
                .on_wake_attach(|app: &mut MediaApp, wake: RuntimeControl| app.attach_wake(wake))
                .on_command(|app: &mut MediaApp, now_ms| {
                    app.now_ms = now_ms as f64;
                })
                .on_unload(|app: &mut MediaApp| app.take_unload_request())
                .on_restore(|app: &mut MediaApp| {
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut MediaApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        other => Err(format!("unknown app '{other}'")),
    }
}

/// Build the media service and seed its clock from the shared runtime.
/// Without this, the first command creates a window at clock zero, putting the
/// first placement poll deadline in the past before the first frame maps.
pub(super) fn build_media_service(
    mut app: MediaApp,
) -> Result<Service<MediaApp>, tinshell_app::ServiceError> {
    let registry = app.register_commands();
    let mut service = Service::new(app, registry)?;
    service.state.now_ms = service.runtime.now_ms() as f64;
    MediaApp::attach_service_hooks(&mut service);
    Ok(service)
}

pub(super) fn mount_lazy_notes(state: &mut HostState) -> Result<(), String> {
    state.mount_app("notes", &[], true)
}

pub(super) fn mount_lazy_files(state: &mut HostState) -> Result<(), String> {
    let restore = state.restoring_lazy;
    state.mount_app("files", &[], restore)
}

pub(super) fn mount_lazy_annotate(state: &mut HostState) -> Result<(), String> {
    state.mount_app("annotate", &[], true)
}

pub(super) fn mount_lazy_media(state: &mut HostState) -> Result<(), String> {
    let restore = state.restoring_lazy;
    state.mount_app("media", &[], restore)
}

pub(super) fn unmount_lazy(state: &mut HostState, app: &str) {
    state.unmount_app(app);
}

pub(super) fn unmount_lazy_notes(state: &mut HostState) {
    unmount_lazy(state, "notes");
}

pub(super) fn unmount_lazy_files(state: &mut HostState) {
    unmount_lazy(state, "files");
}

pub(super) fn unmount_lazy_annotate(state: &mut HostState) {
    unmount_lazy(state, "annotate");
}

pub(super) fn unmount_lazy_media(state: &mut HostState) {
    unmount_lazy(state, "media");
}

/// Deterministic persistent app restore order after outputs are known.
pub const PERSISTENT_RESTORE_ORDER: &[&str] = &["notes", "files", "annotate", "media"];

/// Persistent apps present in `set` in restore order.
pub fn persistent_restore_order(set: &[String]) -> Vec<&'static str> {
    PERSISTENT_RESTORE_ORDER
        .iter()
        .copied()
        .filter(|app| set.iter().any(|member| member == app))
        .collect()
}

pub(super) fn restore_wanted(state: &HostState, app: &str) -> bool {
    match app {
        "notes" => NotesState::for_paths(&state.paths).restore_signal(),
        "files" => files_restore_wanted(state),
        "annotate" => annotate_restore_wanted(state),
        "media" => media_restore_wanted(state),
        _ => false,
    }
}

pub(super) fn notes_restore_wanted(state: &HostState) -> bool {
    restore_wanted(state, "notes")
}

pub(super) fn files_restore_wanted(state: &HostState) -> bool {
    FilesState::for_paths(&state.paths).restore_wanted()
}

pub(super) fn annotate_restore_wanted(state: &HostState) -> bool {
    AnnotateApp::restore_wanted(&state.paths)
}

pub(super) fn media_restore_wanted(state: &HostState) -> bool {
    MediaState::for_paths(&state.paths).restore_signal()
}

pub(super) fn register_lazy_apps(lazy: &mut LazyHost<HostState>, set: &[String]) {
    for app in LAZY_APPS {
        if set.iter().any(|member| member == app) {
            continue;
        }
        let spec = match *app {
            "notes" => LazyAppSpec::new("notes", mount_lazy_notes, unmount_lazy_notes)
                .restore_if(notes_restore_wanted),
            "files" => LazyAppSpec::new("files", mount_lazy_files, unmount_lazy_files)
                .restore_if(files_restore_wanted),
            "annotate" => LazyAppSpec::new("annotate", mount_lazy_annotate, unmount_lazy_annotate)
                .restore_if(annotate_restore_wanted),
            "media" => LazyAppSpec::new("media", mount_lazy_media, unmount_lazy_media)
                .restore_if(media_restore_wanted),
            _ => continue,
        };
        lazy.register(spec);
    }
}
