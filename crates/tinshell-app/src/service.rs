//! App service loop: command dispatch, IPC replies and runtime events.

use std::time::Duration;

use serde_json::json;
use tinshell_ipc::{Call, ErrorKind, PROTOCOL_VERSION, Reply, Request, Response};

use crate::commands::CommandRegistry;
use crate::event::{IpcRequest, RuntimeEvent};
use crate::hooks::ServiceHooks;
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
    hooks: ServiceHooks<S>,
    running: bool,
}

impl<S> Service<S> {
    pub fn new(state: S, registry: CommandRegistry<S>) -> Result<Self, ServiceError> {
        Ok(Self {
            state,
            registry,
            runtime: Runtime::new()?,
            hooks: ServiceHooks::default(),
            running: true,
        })
    }

    pub fn with_runtime(state: S, registry: CommandRegistry<S>, runtime: Runtime) -> Self {
        Self {
            state,
            registry,
            runtime,
            hooks: ServiceHooks::default(),
            running: true,
        }
    }

    /// Attach daemon, capture and timer callbacks to the loop.
    pub fn set_hooks(&mut self, hooks: ServiceHooks<S>) {
        self.hooks = hooks;
    }

    pub fn with_hooks(mut self, hooks: ServiceHooks<S>) -> Self {
        self.hooks = hooks;
        self
    }

    pub fn hooks_mut(&mut self) -> &mut ServiceHooks<S> {
        &mut self.hooks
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
        let loaded = self.hooks.loaded_apps(&self.state);
        let reply = match &request.call {
            Call::Invoke { argv } => self.registry.invoke(&mut self.state, argv),
            Call::ListNamespaces => Reply::json(json!({"namespaces": self.registry.namespaces()})),
            Call::LazyStatus => Reply::json(json!({"loaded": loaded})),
            Call::Ping => Reply::text("pong"),
            Call::Quit => Reply::text("ok"),
        };
        (Response::new(request.id, reply), quit)
    }

    /// Serve one IPC event, sending its reply through the responder. A
    /// deferred handler owns its responder and replies later.
    pub fn serve_ipc(&mut self, request: IpcRequest) -> bool {
        let IpcRequest { request, responder } = request;
        if request.version != PROTOCOL_VERSION {
            let _ = responder.respond(Response::new(
                request.id,
                Reply::error(
                    ErrorKind::Usage,
                    format!(
                        "unsupported protocol version {} (expected {PROTOCOL_VERSION})",
                        request.version
                    ),
                ),
            ));
            return false;
        }
        let quit = matches!(request.call, Call::Quit);
        let loaded = self.hooks.loaded_apps(&self.state);
        match &request.call {
            Call::Invoke { argv } => {
                let _ = self.registry.dispatch(&mut self.state, argv, responder);
            }
            Call::ListNamespaces => {
                let _ = responder.respond_reply(Reply::json(
                    json!({"namespaces": self.registry.namespaces()}),
                ));
            }
            Call::LazyStatus => {
                let _ = responder.respond_reply(Reply::json(json!({"loaded": loaded})));
            }
            Call::Ping => {
                let _ = responder.respond_reply(Reply::text("pong"));
            }
            Call::Quit => {
                let _ = responder.respond_reply(Reply::text("ok"));
            }
        }
        if quit {
            self.stop();
        }
        quit
    }

    /// Earliest app hook deadline in runtime monotonic milliseconds.
    pub fn next_deadline_ms(&mut self) -> Option<u64> {
        self.hooks.next_deadline(&self.state)
    }

    /// Poll the event loop once, running app hooks, dispatching IPC requests
    /// and returning every other event for the app.
    pub fn poll(&mut self, timeout: Option<Duration>) -> Result<Vec<RuntimeEvent>, ServiceError> {
        self.hooks.poll_services(&mut self.state);
        let wait = if timeout == Some(Duration::ZERO) {
            timeout
        } else {
            let now_ms = self.runtime.now_ms();
            self.hooks.cap_timeout(&self.state, timeout, now_ms)
        };
        let events = self.runtime.poll(wait)?;
        let mut out = Vec::new();
        for event in events {
            match event {
                RuntimeEvent::Ipc(request) => {
                    self.serve_ipc(request);
                }
                other => out.push(other),
            }
        }
        let now_ms = self.runtime.now_ms();
        self.hooks.tick(&mut self.state, now_ms);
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
    use tinshell_test_support::ShortTempDir;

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
    fn lazy_status_reports_loaded_apps_from_hooks() {
        let mut service = service();
        service.set_hooks(ServiceHooks::new().with_loaded_apps(|_| vec!["notes".into()]));
        let lazy = service.handle_request(&Request::new(1, Call::LazyStatus));
        assert_eq!(lazy.0.reply, Reply::json(json!({"loaded": ["notes"]})));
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
        let sockets = ShortTempDir::new("service-ipc");
        let path = sockets.join("ipc.sock");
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
    }

    struct PendingState {
        responder: Option<crate::event::CommandResponder>,
    }

    fn hold(
        state: &mut PendingState,
        _args: &[String],
        responder: crate::event::CommandResponder,
    ) -> crate::commands::CommandResult {
        state.responder = Some(responder);
        crate::commands::CommandResult::Deferred
    }

    #[test]
    fn deferred_command_owns_responder_until_late_reply() {
        let mut registry = CommandRegistry::new("demo");
        registry.register_deferred(&["hold"], hold);
        let mut service = Service::new(PendingState { responder: None }, registry).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let responder = crate::event::CommandResponder::new(sender, 42);
        let request = Request::new(
            42,
            Call::Invoke {
                argv: vec!["demo".into(), "hold".into()],
            },
        );
        assert!(!service.serve_ipc(IpcRequest { request, responder }));
        assert!(receiver.try_recv().is_err());
        let responder = service.state.responder.take().unwrap();
        assert!(responder.respond_reply(Reply::text("later")));
        let response = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(response.id, 42);
        assert_eq!(response.reply, Reply::text("later"));
    }

    #[test]
    fn poll_runs_hooks_once_and_ticks_each_loop() {
        struct Counters {
            polls: u32,
            ticks: u32,
        }
        let mut service = Service::new(
            Counters { polls: 0, ticks: 0 },
            CommandRegistry::new("demo"),
        )
        .unwrap();
        let hooks = crate::hooks::ServiceHooks::new()
            .with_poll(|state: &mut Counters| state.polls += 1)
            .with_tick(|state: &mut Counters, _now_ms| state.ticks += 1);
        service.set_hooks(hooks);
        service.poll(Some(Duration::ZERO)).unwrap();
        service.poll(Some(Duration::ZERO)).unwrap();
        assert_eq!(service.state.polls, 2);
        assert_eq!(service.state.ticks, 2);
    }

    #[test]
    fn hooks_poll_tick_and_cap_the_loop_wait() {
        let mut service = service();
        let deadline = service.runtime.now_ms() + 40;
        let hooks = crate::hooks::ServiceHooks::new()
            .with_poll(|state: &mut State| state.value += 1)
            .with_deadline(move |_| Some(deadline))
            .with_tick(|state: &mut State, now_ms| state.value += (now_ms > 0) as i32);
        service.set_hooks(hooks);
        let started = std::time::Instant::now();
        let events = service.poll(None).unwrap();
        assert!(events.is_empty());
        assert!(started.elapsed() >= Duration::from_millis(25));
        assert!(started.elapsed() < Duration::from_secs(2));
        // One poll hook call plus one tick call per loop.
        assert_eq!(service.state.value, 2);
    }
}
