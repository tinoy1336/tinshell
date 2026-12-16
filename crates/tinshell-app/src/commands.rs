//! Per-app command registration and longest-prefix dispatch.

use std::collections::BTreeSet;

use tinshell_ipc::protocol::validate_invoke;
use tinshell_ipc::{ErrorKind, Reply};

use crate::event::CommandResponder;

/// Handler for one command path. The slice holds the tokens after the matched
/// path, so a route registered at `config get` receives the remaining
/// arguments of `config get <path>`.
pub type CommandFn<S> = fn(&mut S, &[String]) -> Reply;

/// Handler that receives the IPC responder and may reply immediately or keep
/// the responder for a later reply.
pub type DeferredCommandFn<S> = fn(&mut S, &[String], CommandResponder) -> CommandResult;

/// Result of a deferred-capable command handler.
#[derive(Debug)]
pub enum CommandResult {
    Reply(Reply),
    Deferred,
}

enum Handler<S> {
    Immediate(CommandFn<S>),
    Deferred(DeferredCommandFn<S>),
}

struct Route<S> {
    namespace: String,
    path: Vec<String>,
    handler: Handler<S>,
}

/// Command tree for one or more namespaces in an app process.
pub struct CommandRegistry<S> {
    primary: String,
    namespaces: BTreeSet<String>,
    routes: Vec<Route<S>>,
}

impl<S> Default for CommandRegistry<S> {
    fn default() -> Self {
        Self::new("")
    }
}

impl<S> CommandRegistry<S> {
    /// Create a registry whose primary namespace is `namespace`.
    pub fn new(namespace: impl Into<String>) -> Self {
        let primary = namespace.into();
        let mut namespaces = BTreeSet::new();
        if !primary.is_empty() {
            namespaces.insert(primary.clone());
        }
        Self {
            primary,
            namespaces,
            routes: Vec::new(),
        }
    }

    /// Primary namespace, used by `register` and `register_stub`.
    pub fn primary_namespace(&self) -> &str {
        &self.primary
    }

    /// Declare an additional namespace served by this process.
    pub fn register_namespace(&mut self, namespace: impl Into<String>) {
        self.namespaces.insert(namespace.into());
    }

    /// Register a handler under the primary namespace.
    pub fn register(&mut self, path: &[&str], handler: CommandFn<S>) {
        let namespace = self.primary.clone();
        self.register_in(&namespace, path, handler);
    }

    /// Register a handler under an explicit namespace.
    pub fn register_in(&mut self, namespace: &str, path: &[&str], handler: CommandFn<S>) {
        self.insert_route(namespace, path, Handler::Immediate(handler));
    }

    /// Register a handler under the primary namespace that can answer through
    /// the IPC responder after it returns.
    pub fn register_deferred(&mut self, path: &[&str], handler: DeferredCommandFn<S>) {
        let namespace = self.primary.clone();
        self.register_deferred_in(&namespace, path, handler);
    }

    /// Register a deferred-capable handler under an explicit namespace.
    pub fn register_deferred_in(
        &mut self,
        namespace: &str,
        path: &[&str],
        handler: DeferredCommandFn<S>,
    ) {
        self.insert_route(namespace, path, Handler::Deferred(handler));
    }

    fn insert_route(&mut self, namespace: &str, path: &[&str], handler: Handler<S>) {
        self.namespaces.insert(namespace.to_string());
        let path: Vec<String> = path.iter().map(|part| (*part).to_string()).collect();
        if let Some(route) = self
            .routes
            .iter_mut()
            .find(|route| route.namespace == namespace && route.path == path)
        {
            route.handler = handler;
            return;
        }
        self.routes.push(Route {
            namespace: namespace.to_string(),
            path,
            handler,
        });
    }

    /// Register a placeholder handler that reports an unfinished command.
    pub fn register_stub(&mut self, path: &[&str]) {
        self.register(path, unavailable_command);
    }

    /// Register a placeholder handler under an explicit namespace.
    pub fn register_stub_in(&mut self, namespace: &str, path: &[&str]) {
        self.register_in(namespace, path, unavailable_command);
    }

    /// Namespaces this registry answers.
    pub fn namespaces(&self) -> Vec<String> {
        self.namespaces.iter().cloned().collect()
    }

    /// Registered command paths for one namespace, in registration order.
    pub fn command_paths(&mut self, namespace: &str) -> Vec<Vec<String>> {
        self.routes
            .iter()
            .filter(|route| route.namespace == namespace)
            .map(|route| route.path.clone())
            .collect()
    }

    /// True when a handler exists at exactly `namespace` and `path`.
    pub fn has_route(&self, namespace: &str, path: &[&str]) -> bool {
        self.routes
            .iter()
            .any(|route| route.namespace == namespace && route.path == path)
    }

    fn resolve<'a>(&'a self, argv: &'a [String]) -> Result<(&'a Route<S>, &'a [String]), Reply> {
        if let Err((kind, message)) = validate_invoke(argv) {
            return Err(Reply::error(kind, message));
        }
        let namespace = argv[0].as_str();
        let tokens = &argv[1..];
        if !self.namespaces.contains(namespace) {
            return Err(Reply::error(
                ErrorKind::UnknownCommand,
                format!("unknown namespace '{namespace}'"),
            ));
        }
        let mut best: Option<&Route<S>> = None;
        for route in &self.routes {
            if route.namespace != namespace || route.path.len() > tokens.len() {
                continue;
            }
            if route
                .path
                .iter()
                .zip(tokens)
                .all(|(part, token)| part == token)
                && best.is_none_or(|current| route.path.len() > current.path.len())
            {
                best = Some(route);
            }
        }
        match best {
            Some(route) => Ok((route, &tokens[route.path.len()..])),
            None => {
                let available: BTreeSet<&str> = self
                    .routes
                    .iter()
                    .filter(|route| route.namespace == namespace)
                    .filter_map(|route| route.path.first().map(String::as_str))
                    .collect();
                Err(Reply::error(
                    ErrorKind::UnknownCommand,
                    format!(
                        "unknown command '{}' under '{}'. Available: {}",
                        tokens.join(" "),
                        namespace,
                        available.into_iter().collect::<Vec<_>>().join(", ")
                    ),
                ))
            }
        }
    }

    /// Dispatch an argv whose first token is the namespace.
    pub fn invoke(&self, state: &mut S, argv: &[String]) -> Reply {
        match self.resolve(argv) {
            Ok((route, args)) => match route.handler {
                Handler::Immediate(handler) => handler(state, args),
                Handler::Deferred(_) => {
                    Reply::error(ErrorKind::Unavailable, "command requires an IPC responder")
                }
            },
            Err(reply) => reply,
        }
    }

    /// Dispatch an argv for one IPC request. Immediate replies go through
    /// `responder`; a deferred handler keeps its clone and replies later.
    /// Returns true when the reply was deferred.
    pub fn dispatch(&self, state: &mut S, argv: &[String], responder: CommandResponder) -> bool {
        match self.resolve(argv) {
            Ok((route, args)) => match route.handler {
                Handler::Immediate(handler) => {
                    let reply = handler(state, args);
                    let _ = responder.respond_reply(reply);
                    false
                }
                Handler::Deferred(handler) => match handler(state, args, responder.clone()) {
                    CommandResult::Reply(reply) => {
                        let _ = responder.respond_reply(reply);
                        false
                    }
                    CommandResult::Deferred => true,
                },
            },
            Err(reply) => {
                let _ = responder.respond_reply(reply);
                false
            }
        }
    }
}

/// Placeholder reply for a command that the app scaffold has not implemented.
pub fn unavailable_command<S>(_: &mut S, _: &[String]) -> Reply {
    Reply::error(ErrorKind::Unavailable, "command not implemented")
}

/// Standard `ping` handler.
pub fn ping<S>(_: &mut S, _: &[String]) -> Reply {
    Reply::text("pong")
}

/// Reply from a boolean command such as `toggle` when the app state has no UI
/// yet. Returns ok so route tests can assert the command exists.
pub fn ok_stub<S>(_: &mut S, _: &[String]) -> Reply {
    Reply::text("ok")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct State {
        calls: Vec<String>,
    }

    fn set_value(state: &mut State, args: &[String]) -> Reply {
        state.calls.push(args.join(" "));
        Reply::json(json!({"set": args}))
    }

    #[test]
    fn longest_prefix_wins_and_receives_remaining_tokens() {
        let mut registry = CommandRegistry::new("demo");
        registry.register(&["config", "get"], |_, _| Reply::text("get"));
        registry.register(&["config", "set"], set_value);
        registry.register(&["ping"], ping);
        let mut state = State { calls: Vec::new() };
        let argv = vec![
            "demo".into(),
            "config".into(),
            "set".into(),
            "layout.width".into(),
            "12".into(),
        ];
        let reply = registry.invoke(&mut state, &argv);
        assert_eq!(reply, Reply::json(json!({"set": ["layout.width", "12"]})));
        assert_eq!(state.calls, vec!["layout.width 12"]);
        assert_eq!(
            registry.invoke(&mut state, &["demo".into(), "ping".into()]),
            Reply::text("pong")
        );
    }

    #[test]
    fn unknown_namespace_and_command_return_structured_errors() {
        let mut registry: CommandRegistry<()> = CommandRegistry::new("demo");
        registry.register_stub(&["debug", "geo"]);
        let mut state = ();
        let missing_ns = registry.invoke(&mut state, &["other".into(), "ping".into()]);
        assert!(matches!(
            missing_ns,
            Reply::Error {
                error: ErrorKind::UnknownCommand,
                ..
            }
        ));
        let missing = registry.invoke(&mut state, &["demo".into(), "nope".into()]);
        match missing {
            Reply::Error { error, message } => {
                assert_eq!(error, ErrorKind::UnknownCommand);
                assert!(message.contains("debug"));
            }
            _ => panic!("expected error"),
        }
    }

    #[test]
    fn namespace_declaration_and_route_queries() {
        let mut registry: CommandRegistry<()> = CommandRegistry::new("dock");
        registry.register_namespace("applets");
        registry.register_stub_in("applets", &["volume", "get"]);
        assert_eq!(registry.namespaces(), vec!["applets", "dock"]);
        assert!(registry.has_route("applets", &["volume", "get"]));
        assert!(!registry.has_route("applets", &["volume", "set"]));
    }
}
