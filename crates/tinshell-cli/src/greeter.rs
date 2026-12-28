//! Greeter entry binary built over the greeter app crate.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use tinshell_app::{AppEnv, RuntimeEvent, WindowBridge};
use tinshell_greeter::app::GreeterApp;
use tinshell_greeter::mode::{RunMode, preview_mode_arg};
use tinshell_paths::{Deployment, SystemEnv};

/// Resolve the instance name used for the greeter IPC socket.
pub fn socket_instance(deployment: Deployment, identity_instance: &str) -> String {
    if deployment == Deployment::Production && identity_instance == "shell" {
        "greeter".to_string()
    } else {
        identity_instance.to_string()
    }
}

/// Parse an optional preview argument. Returns the preview mode or an error.
pub fn parse_preview_arg(args: &[String]) -> Result<Option<RunMode>, String> {
    match args {
        [] => Ok(None),
        [one] => preview_mode_arg(one)
            .map(Some)
            .ok_or_else(|| format!("unknown preview mode '{one}'")),
        _ => Err("greeter accepts at most one preview argument".to_string()),
    }
}

/// Run the greeter binary.
pub fn run(args: &[String]) -> ExitCode {
    let arg_mode = match parse_preview_arg(args) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("tinshell-greeter: {error}");
            return ExitCode::from(1);
        }
    };
    let env = match AppEnv::resolve("greeter", "greeter", &SystemEnv) {
        Ok(env) => env,
        Err(error) => {
            eprintln!("tinshell-greeter: {error}");
            return ExitCode::from(1);
        }
    };
    let mode = arg_mode.unwrap_or_else(|| RunMode::from_env(&SystemEnv));
    let socket_instance = socket_instance(env.paths.deployment, env.identity.instance());
    let app = match GreeterApp::mount(env, mode, &[]) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("tinshell-greeter: {error}");
            return ExitCode::from(1);
        }
    };
    tinshell_ui::image::warm_gpu_images();
    let mut service = match app.service() {
        Ok(service) => service,
        Err(error) => {
            eprintln!("tinshell-greeter: {error}");
            return ExitCode::from(1);
        }
    };
    let wake = service.runtime.wake_handle();
    service.state.set_auth_wake(wake);
    let socket_path = service
        .state
        .env
        .paths
        .instance_socket_path(&socket_instance);
    if let Err(error) = service.runtime.attach_ipc(&socket_path) {
        eprintln!("tinshell-greeter: ipc socket unavailable: {error}");
    }
    let wayland = service.runtime.connect_wayland().is_ok();
    let mut bridge = WindowBridge::new(1.0);
    if wayland {
        present_greeter(&mut bridge, &mut service);
    }
    if mode.is_lock() {
        eprintln!("[greeter] lock mode starting");
    }
    let mut last_second = Instant::now();
    loop {
        if service.state.quit_requested || !service.is_running() {
            break;
        }
        if !service.state.mode.is_preview()
            && service.state.take_handoff_request()
            && let Err(error) = service.state.spawn_handoff()
        {
            eprintln!("tinshell-greeter: handoff spawn failed: {error}");
        }
        if service.state.take_deferred_quit() {
            if wayland && let Err(error) = service.runtime.unlock_session_lock() {
                eprintln!("tinshell-greeter: session unlock failed: {error}");
            }
            break;
        }
        if last_second.elapsed() >= Duration::from_secs(1) {
            last_second = Instant::now();
            service.state.sync_clock();
        }
        let poll_ms = service
            .state
            .next_deadline_ms()
            .map(|deadline| deadline.saturating_sub(service.runtime.now_ms()).min(100))
            .unwrap_or(100)
            .max(1);
        match service.poll(Some(Duration::from_millis(poll_ms))) {
            Ok(events) => {
                if wayland {
                    for event in events {
                        match event {
                            RuntimeEvent::Window(event) => {
                                if let Err(error) = bridge.handle_event(
                                    &mut service.runtime,
                                    &mut service.state,
                                    &event,
                                ) {
                                    eprintln!("tinshell-greeter: window event failed: {error}");
                                }
                            }
                            RuntimeEvent::Output(event) => {
                                bridge.output_event(&mut service.state, &event);
                            }
                            RuntimeEvent::Timer(_)
                            | RuntimeEvent::Service(_)
                            | RuntimeEvent::Ipc(_) => {}
                        }
                    }
                    present_greeter(&mut bridge, &mut service);
                }
            }
            Err(error) => {
                eprintln!("tinshell-greeter: {error}");
                return ExitCode::from(1);
            }
        }
    }
    if wayland {
        let _ = bridge.destroy_all(&mut service.runtime);
        if let Err(error) = service.runtime.roundtrip_wayland() {
            eprintln!("tinshell-greeter: teardown roundtrip failed: {error}");
        }
    }
    ExitCode::SUCCESS
}

fn present_greeter(bridge: &mut WindowBridge, service: &mut tinshell_app::Service<GreeterApp>) {
    if let Err(error) = bridge.sync(&mut service.runtime, &service.state) {
        eprintln!("tinshell-greeter: window sync failed: {error}");
        return;
    }
    bridge.mark_all_dirty();
    if let Err(error) = bridge.present_dirty(&mut service.runtime, &mut service.state) {
        eprintln!("tinshell-greeter: window present failed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_shell_identity_uses_greeter_socket_name() {
        assert_eq!(socket_instance(Deployment::Production, "shell"), "greeter");
        assert_eq!(socket_instance(Deployment::Development, "shell"), "shell");
        assert_eq!(socket_instance(Deployment::Development, "v2dev"), "v2dev");
    }

    #[test]
    fn preview_arg_accepts_documented_values_and_rejects_others() {
        assert_eq!(parse_preview_arg(&[]), Ok(None));
        assert_eq!(
            parse_preview_arg(&["1".to_string()]),
            Ok(Some(RunMode::PreviewLogin))
        );
        assert_eq!(
            parse_preview_arg(&["login".to_string()]),
            Ok(Some(RunMode::PreviewLogin))
        );
        assert_eq!(
            parse_preview_arg(&["lock".to_string()]),
            Ok(Some(RunMode::PreviewLock))
        );
        assert!(parse_preview_arg(&["harness".to_string()]).is_err());
        assert!(parse_preview_arg(&["a".to_string(), "b".to_string()]).is_err());
    }
}
