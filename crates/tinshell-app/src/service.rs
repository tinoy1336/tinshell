//! App service loop: command dispatch, IPC replies and runtime events.

use std::time::Duration;

use serde_json::json;
use tinshell_ipc::{Call, ErrorKind, PROTOCOL_VERSION, Reply, Request, Response};

use crate::commands::CommandRegistry;
use crate::event::{IpcRequest, RuntimeEvent};
use crate::runtime::{Runtime, RuntimeError};

/// Service loop errors.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("runtime failed: {0}")]
    Runtime(#[from] RuntimeError),
    #[error("ipc failed: {0}")]
    Ipc(String),
}

/// One app process: owning state, command registry and runtime.
pub struct Service<S> {
    pub state: S,
    pub registry: CommandRegistry<S>,
    pub runtime: Runtime,
    running: bool,
}

impl<S> Service<S> {
    pub fn new(state: S, registry: CommandRegistry<S>) -> Result<Self, ServiceError> {
        Ok(Self {
            state,
            registry,
            runtime: Runtime::new()?,
            running: true,
        })
    }

    pub fn with_runtime(state: S, registry: CommandRegistry<S>, runtime: Runtime) -> Self {
        Self {
            state,
            registry,
            runtime,
            running: true,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.runtime.stop();
    }

    /// Dispatch one protocol request. Returns the response and whether the
    /// service should stop.
    pub fn handle_request(&mut self, request: &Request) -> (Response, bool) {
        if request.version != PROTOCOL_VERSION {
            let reply = Reply::error(
                ErrorKind::Usage,
                format!(
                    "unsupported protocol version {} (expected {PROTOCOL_VERSION})",
                    request.version
                ),
            );
            return (Response::new(request.id, reply), false);
        }
        let quit = matches!(request.call, Call::Quit);
        let reply = match &request.call {
            Call::Invoke { argv } => self.registry.invoke(&mut self.state, argv),
            Call::ListNamespaces => Reply::json(json!({"namespaces": self.registry.namespaces()})),
            Call::LazyStatus => Reply::json(json!({"loaded": []})),
            Call::Ping => Reply::text("pong"),
            Call::Quit => Reply::text("ok"),
        };
        (Response::new(request.id, reply), quit)
    }

    /// Serve one IPC event, sending its reply through the responder.
    pub fn serve_ipc(&mut self, request: IpcRequest) -> bool {
        let IpcRequest { request, responder } = request;
        let (response, quit) = self.handle_request(&request);
        let _ = responder.respond(response);
        if quit {
            self.stop();
        }
        quit
    }

    /// Poll the event loop once, dispatching IPC requests inline and
    /// returning every other event for the app.
    pub fn poll(&mut self, timeout: Option<Duration>) -> Result<Vec<RuntimeEvent>, ServiceError> {
        let events = self.runtime.poll(timeout)?;
        let mut out = Vec::new();
        for event in events {
            match event {
                RuntimeEvent::Ipc(request) => {
                    self.serve_ipc(request);
                }
                other => out.push(other),
            }
        }
        if !self.running {
            self.runtime.stop();
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{CommandRegistry, ping};
    use serde_json::json;
    use std::time::Duration;

    struct State {
        value: i32,
    }

    fn echo(state: &mut State, args: &[String]) -> Reply {
        state.value += 1;
        Reply::json(json!({"value": state.value, "args": args}))
    }

    fn service() -> Service<State> {
        let mut registry = CommandRegistry::new("demo");
        registry.register(&["ping"], ping);
        registry.register(&["inc"], echo);
        Service::new(State { value: 0 }, registry).unwrap()
    }

    #[test]
    fn invoke_uses_registered_handlers_and_reports_quit() {
        let mut service = service();
        let invoke = Request::new(
            1,
            Call::Invoke {
                argv: vec!["demo".into(), "inc".into(), "a".into()],
            },
        );
        let (response, quit) = service.handle_request(&invoke);
        assert!(!quit);
        assert_eq!(
            response.reply,
            Reply::json(json!({"value": 1, "args": ["a"]}))
        );
        let ping = Request::new(2, Call::Ping);
        assert_eq!(service.handle_request(&ping).0.reply, Reply::text("pong"));
        let quit = Request::new(3, Call::Quit);
        let (response, should_quit) = service.handle_request(&quit);
        assert!(should_quit);
        assert_eq!(response.reply, Reply::text("ok"));
    }

    #[test]
    fn list_namespaces_and_lazy_status_return_json() {
        let mut service = service();
        let list = service.handle_request(&Request::new(1, Call::ListNamespaces));
        assert_eq!(list.0.reply, Reply::json(json!({"namespaces": ["demo"]})));
        let lazy = service.handle_request(&Request::new(2, Call::LazyStatus));
        assert_eq!(lazy.0.reply, Reply::json(json!({"loaded": []})));
    }

    #[test]
    fn protocol_version_mismatch_keeps_connection_open() {
        let mut service = service();
        let mut request = Request::new(1, Call::Ping);
        request.version = 99;
        let (response, quit) = service.handle_request(&request);
        assert!(!quit);
        assert!(matches!(
            response.reply,
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
    }

    #[test]
    fn poll_returns_non_ipc_events() {
        let mut service = service();
        assert!(
            service
                .runtime
                .post(RuntimeEvent::Service(crate::event::ServiceEvent::new(
                    "test",
                    "tick",
                    json!(1)
                )))
        );
        let events = service.poll(Some(Duration::ZERO)).unwrap();
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn runtime_serves_ipc_requests_through_registry() {
        let path = std::env::temp_dir().join(format!("v2-ipc-test-{}.sock", std::process::id()));
        let mut service = service();
        service.runtime.attach_ipc(&path).unwrap();
        let client_path = path.clone();
        let handle = std::thread::spawn(move || {
            tinshell_ipc::send_call(
                &client_path,
                21,
                Call::Invoke {
                    argv: vec!["demo".into(), "inc".into(), "x".into()],
                },
            )
            .unwrap()
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !handle.is_finished() && std::time::Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(20))).unwrap();
        }
        let response = handle.join().unwrap();
        assert_eq!(response.id, 21);
        assert_eq!(
            response.reply,
            Reply::json(json!({"value": 1, "args": ["x"]}))
        );
        drop(service);
        let _ = std::fs::remove_file(path);
    }
}
