//! Command routing: map order, live scan, cold start and exit-code outcomes.
//!
//! A request routes to the first live instance hosting its namespace. The
//! route map lists preferred instances in priority order; any other live
//! instance is checked next so a dynamic combination routes without a map
//! edit. Only when nothing serves the app does the first map entry cold start.
//! An app absent from the map is live-scan only and never cold-started.

use std::collections::BTreeMap;
use std::fmt;

use thiserror::Error;

use crate::protocol::{Reply, exit_code_for_reply, validate_invoke, validate_namespace};

/// Parsed route map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteMap {
    entries: BTreeMap<String, Vec<String>>,
}

/// Route map parse errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum RouteMapError {
    #[error("line {line}: expected <app>=<instance>[,<instance>...]")]
    Malformed { line: usize },
    #[error("line {line}: invalid app name '{value}'")]
    InvalidApp { line: usize, value: String },
    #[error("line {line}: invalid instance name '{value}'")]
    InvalidInstance { line: usize, value: String },
    #[error("line {line}: app '{app}' is listed twice")]
    DuplicateApp { line: usize, app: String },
}

impl RouteMap {
    /// Parse route-map text: blank lines and `#` comments are skipped.
    pub fn parse(text: &str) -> Result<Self, RouteMapError> {
        let mut entries = BTreeMap::new();
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((app, rest)) = trimmed.split_once('=') else {
                return Err(RouteMapError::Malformed { line });
            };
            let app = app.trim();
            if !validate_namespace(app) {
                return Err(RouteMapError::InvalidApp {
                    line,
                    value: app.to_string(),
                });
            }
            let mut instances = Vec::new();
            for part in rest.split(',') {
                let instance = part.trim();
                if !valid_instance(instance) {
                    return Err(RouteMapError::InvalidInstance {
                        line,
                        value: instance.to_string(),
                    });
                }
                if !instances.iter().any(|existing| existing == instance) {
                    instances.push(instance.to_string());
                }
            }
            if instances.is_empty() {
                return Err(RouteMapError::Malformed { line });
            }
            if entries.contains_key(app) {
                return Err(RouteMapError::DuplicateApp {
                    line,
                    app: app.to_string(),
                });
            }
            entries.insert(app.to_string(), instances);
        }
        Ok(Self { entries })
    }

    /// Instance priority list for one app, or `None` when the map has no row.
    pub fn instances_for(&self, app: &str) -> Option<&[String]> {
        self.entries.get(app).map(Vec::as_slice)
    }

    /// All map entries.
    pub fn entries(&self) -> &BTreeMap<String, Vec<String>> {
        &self.entries
    }
}

fn valid_instance(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
}

/// Transport failure between router and instance.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct TransportError {
    pub message: String,
}

impl TransportError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Router failures and their exit codes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RouteError {
    #[error("tinshell-route: {0}")]
    Usage(String),
    #[error(
        "tinshell-route: no live instance serves '{app}' (no route-map entry in route-map.conf)"
    )]
    NoRouteEntry { app: String },
    #[error("tinshell-route: no live instance serves '{app}' (cold start disabled)")]
    NoLiveNoStart { app: String },
    #[error("tinshell-route: '{app}' never became servable")]
    ColdStartFailed { app: String, instance: String },
    #[error("tinshell-route: {0}")]
    Transport(String),
}

impl RouteError {
    /// CLI exit code: 2 for a no-start miss, 1 for every other route failure.
    pub fn exit_code(&self) -> i32 {
        match self {
            RouteError::NoLiveNoStart { .. } => 2,
            _ => 1,
        }
    }
}

/// Result of routing one command.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteOutcome {
    Reply(Reply),
    Error(RouteError),
}

impl RouteOutcome {
    /// CLI exit code.
    pub fn exit_code(&self) -> i32 {
        match self {
            RouteOutcome::Reply(reply) => exit_code_for_reply(reply),
            RouteOutcome::Error(error) => error.exit_code(),
        }
    }

    /// Stdout text for a reply, or the error line for stderr.
    pub fn stdout(&self) -> Option<String> {
        match self {
            RouteOutcome::Reply(reply) => reply.stdout(),
            RouteOutcome::Error(_) => None,
        }
    }

    /// Stderr text for a route error.
    pub fn stderr(&self) -> Option<String> {
        match self {
            RouteOutcome::Reply(_) => None,
            RouteOutcome::Error(error) => Some(format!("{error}\n")),
        }
    }
}

/// Operations the router needs from its surroundings.
pub trait RouterIo {
    /// Names of live instances in discovery order.
    fn live_instances(&self) -> Vec<String>;
    /// True when an instance answers the app namespace.
    fn serves(&mut self, instance: &str, app: &str) -> bool;
    /// Forward argv to an instance and return its reply.
    fn forward(&mut self, instance: &str, argv: &[String]) -> Result<Reply, TransportError>;
    /// Cold-start an instance, wait for it to serve, and report success.
    fn cold_start(&mut self, instance: &str) -> bool;
}

/// Route one command argv through the map and live instances.
pub fn route(
    map: &RouteMap,
    argv: &[String],
    no_start: bool,
    io: &mut dyn RouterIo,
) -> RouteOutcome {
    if let Err((_, message)) = validate_invoke(argv) {
        return RouteOutcome::Error(RouteError::Usage(message));
    }
    let app = argv[0].as_str();
    let mapped = map.instances_for(app).map(<[String]>::to_vec);
    let mut probed: Vec<String> = Vec::new();

    if let Some(instances) = &mapped {
        for instance in instances {
            if probed.iter().any(|existing| existing == instance) {
                continue;
            }
            probed.push(instance.clone());
            if io.serves(instance, app) {
                return forward(io, instance, argv);
            }
        }
    }

    for instance in io.live_instances() {
        if probed.iter().any(|existing| existing == &instance) {
            continue;
        }
        probed.push(instance.clone());
        if io.serves(&instance, app) {
            return forward(io, &instance, argv);
        }
    }

    let Some(instances) = mapped else {
        return RouteOutcome::Error(RouteError::NoRouteEntry {
            app: app.to_string(),
        });
    };
    if no_start {
        return RouteOutcome::Error(RouteError::NoLiveNoStart {
            app: app.to_string(),
        });
    }
    let first = instances
        .first()
        .cloned()
        .expect("route map entries are non-empty");
    if !io.cold_start(&first) {
        return RouteOutcome::Error(RouteError::ColdStartFailed {
            app: app.to_string(),
            instance: first,
        });
    }
    forward(io, &first, argv)
}

fn forward(io: &mut dyn RouterIo, instance: &str, argv: &[String]) -> RouteOutcome {
    match io.forward(instance, argv) {
        Ok(reply) => RouteOutcome::Reply(reply),
        Err(error) => RouteOutcome::Error(RouteError::Transport(error.message)),
    }
}

impl fmt::Display for RouteOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteOutcome::Reply(reply) => {
                write!(f, "{}", reply.stdout().unwrap_or_default().trim_end())
            }
            RouteOutcome::Error(error) => write!(f, "{error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ErrorKind;
    use serde_json::json;

    struct FakeIo {
        live: Vec<String>,
        serves: Vec<(String, String)>,
        forwarded: Vec<(String, Vec<String>)>,
        cold_starts: Vec<String>,
        cold_start_ok: bool,
    }

    impl FakeIo {
        fn new(live: &[&str], serves: &[(&str, &str)]) -> Self {
            Self {
                live: live.iter().map(|s| s.to_string()).collect(),
                serves: serves
                    .iter()
                    .map(|(instance, app)| (instance.to_string(), app.to_string()))
                    .collect(),
                forwarded: Vec::new(),
                cold_starts: Vec::new(),
                cold_start_ok: true,
            }
        }
    }

    impl RouterIo for FakeIo {
        fn live_instances(&self) -> Vec<String> {
            self.live.clone()
        }

        fn serves(&mut self, instance: &str, app: &str) -> bool {
            self.serves.iter().any(|(i, a)| i == instance && a == app)
        }

        fn forward(&mut self, instance: &str, argv: &[String]) -> Result<Reply, TransportError> {
            self.forwarded.push((instance.to_string(), argv.to_vec()));
            if argv.get(1).map(String::as_str) == Some("json-fail") {
                return Ok(Reply::json(json!({"ok": false})));
            }
            if argv.get(1).map(String::as_str) == Some("fail") {
                return Ok(Reply::error(ErrorKind::Cancelled, "cancelled"));
            }
            Ok(Reply::text("ok"))
        }

        fn cold_start(&mut self, instance: &str) -> bool {
            self.cold_starts.push(instance.to_string());
            self.cold_start_ok
        }
    }

    #[test]
    fn parse_reads_ordered_instances_and_skips_comments() {
        let map =
            RouteMap::parse("# comment\n\ndock=shell,dock\napplets=shell, dock ,shell\n").unwrap();
        assert_eq!(
            map.instances_for("dock"),
            Some(["shell".to_string(), "dock".to_string()].as_slice())
        );
        assert_eq!(
            map.instances_for("applets"),
            Some(["shell".to_string(), "dock".to_string()].as_slice())
        );
        assert_eq!(map.instances_for("missing"), None);
    }

    #[test]
    fn parse_rejects_malformed_lines_and_invalid_names() {
        assert_eq!(
            RouteMap::parse("no-equals").unwrap_err(),
            RouteMapError::Malformed { line: 1 }
        );
        assert_eq!(
            RouteMap::parse("=shell").unwrap_err(),
            RouteMapError::InvalidApp {
                line: 1,
                value: String::new(),
            }
        );
        assert_eq!(
            RouteMap::parse("dock=bad name").unwrap_err(),
            RouteMapError::InvalidInstance {
                line: 1,
                value: "bad name".into(),
            }
        );
        assert_eq!(
            RouteMap::parse("dock=shell\ndock=shell\n").unwrap_err(),
            RouteMapError::DuplicateApp {
                line: 2,
                app: "dock".into(),
            }
        );
        assert_eq!(
            RouteMap::parse("dock=\n").unwrap_err(),
            RouteMapError::InvalidInstance {
                line: 1,
                value: String::new(),
            }
        );
    }

    #[test]
    fn routes_to_first_map_instance_serving_the_app() {
        let map = RouteMap::parse("dock=shell,dock\n").unwrap();
        let mut io = FakeIo::new(&["shell", "dock"], &[("shell", "dock")]);
        let argv = vec!["dock".into(), "ping".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(outcome.exit_code(), 0);
        assert_eq!(outcome.stdout(), Some("ok\n".to_string()));
        assert_eq!(
            io.forwarded,
            vec![("shell".to_string(), vec!["dock".into(), "ping".into()])]
        );
        assert!(io.cold_starts.is_empty());
    }

    #[test]
    fn falls_back_to_dev_island_from_map() {
        let map = RouteMap::parse("notes=shell,notes\n").unwrap();
        let mut io = FakeIo::new(&["notes"], &[("notes", "notes")]);
        let argv = vec!["notes".into(), "open".into(), "x.md".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(outcome.exit_code(), 0);
        assert_eq!(io.forwarded[0].0, "notes");
        assert!(io.cold_starts.is_empty());
    }

    #[test]
    fn live_scan_finds_unlisted_instance_without_map_entry() {
        let map = RouteMap::parse("dock=shell,dock\n").unwrap();
        let mut io = FakeIo::new(&["combo"], &[("combo", "applets")]);
        let argv = vec!["applets".into(), "volume".into(), "get".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(outcome.exit_code(), 0);
        assert_eq!(io.forwarded[0].0, "combo");
        assert!(io.cold_starts.is_empty());
    }

    #[test]
    fn skipped_map_instances_are_not_probed_twice() {
        let map = RouteMap::parse("dock=shell,shell\n").unwrap();
        let mut io = FakeIo::new(&["shell", "extra"], &[("extra", "dock")]);
        let argv = vec!["dock".into(), "ping".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(outcome.exit_code(), 0);
        assert_eq!(io.forwarded[0].0, "extra");
    }

    #[test]
    fn unknown_app_without_map_entry_exits_one_without_spawning() {
        let map = RouteMap::parse("dock=shell,dock\n").unwrap();
        let mut io = FakeIo::new(&["shell"], &[]);
        let argv = vec!["bogus".into(), "ping".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(
            outcome,
            RouteOutcome::Error(RouteError::NoRouteEntry {
                app: "bogus".into()
            })
        );
        assert_eq!(outcome.exit_code(), 1);
        assert!(io.cold_starts.is_empty());
        assert!(io.forwarded.is_empty());
    }

    #[test]
    fn no_start_miss_exits_two() {
        let map = RouteMap::parse("dock=shell,dock\n").unwrap();
        let mut io = FakeIo::new(&[], &[]);
        let argv = vec!["dock".into(), "ping".into()];
        let outcome = route(&map, &argv, true, &mut io);
        assert_eq!(
            outcome,
            RouteOutcome::Error(RouteError::NoLiveNoStart { app: "dock".into() })
        );
        assert_eq!(outcome.exit_code(), 2);
        assert!(io.cold_starts.is_empty());
    }

    #[test]
    fn cold_starts_first_instance_once_then_forwards() {
        let map = RouteMap::parse("dock=shell,dock\n").unwrap();
        let mut io = FakeIo::new(&[], &[]);
        let argv = vec!["dock".into(), "ping".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(outcome.exit_code(), 0);
        assert_eq!(io.cold_starts, vec!["shell".to_string()]);
        assert_eq!(io.forwarded[0].0, "shell");
    }

    #[test]
    fn cold_start_failure_exits_one() {
        let map = RouteMap::parse("dock=shell,dock\n").unwrap();
        let mut io = FakeIo::new(&[], &[]);
        io.cold_start_ok = false;
        let argv = vec!["dock".into(), "ping".into()];
        let outcome = route(&map, &argv, false, &mut io);
        assert_eq!(
            outcome,
            RouteOutcome::Error(RouteError::ColdStartFailed {
                app: "dock".into(),
                instance: "shell".into()
            })
        );
        assert_eq!(outcome.exit_code(), 1);
    }

    #[test]
    fn error_reply_exits_one_and_json_envelope_exits_zero() {
        let map = RouteMap::parse("dock=shell\n").unwrap();
        let mut io = FakeIo::new(&["shell"], &[("shell", "dock")]);
        let fail = route(&map, &["dock".into(), "fail".into()], false, &mut io);
        assert_eq!(fail.exit_code(), 1);
        assert_eq!(fail.stdout(), Some("error: cancelled\n".to_string()));

        let json_fail = route(&map, &["dock".into(), "json-fail".into()], false, &mut io);
        assert_eq!(json_fail.exit_code(), 0);
        assert_eq!(json_fail.stdout(), Some("{\"ok\":false}\n".to_string()));
        assert!(json_fail.stderr().is_none());
    }

    #[test]
    fn usage_errors_exit_one() {
        let map = RouteMap::parse("dock=shell\n").unwrap();
        let mut io = FakeIo::new(&["shell"], &[]);
        let empty = route(&map, &[], false, &mut io);
        assert_eq!(empty.exit_code(), 1);
        assert!(matches!(empty, RouteOutcome::Error(RouteError::Usage(_))));
        let missing_command = route(&map, &["dock".into()], false, &mut io);
        assert_eq!(missing_command.exit_code(), 1);
    }

    #[test]
    fn transport_failure_exits_one() {
        struct FailingIo;
        impl RouterIo for FailingIo {
            fn live_instances(&self) -> Vec<String> {
                vec!["shell".into()]
            }
            fn serves(&mut self, _instance: &str, _app: &str) -> bool {
                true
            }
            fn forward(
                &mut self,
                _instance: &str,
                _argv: &[String],
            ) -> Result<Reply, TransportError> {
                Err(TransportError::new("connection refused"))
            }
            fn cold_start(&mut self, _instance: &str) -> bool {
                false
            }
        }
        let map = RouteMap::parse("dock=shell\n").unwrap();
        let outcome = route(&map, &["dock".into(), "ping".into()], false, &mut FailingIo);
        assert_eq!(
            outcome,
            RouteOutcome::Error(RouteError::Transport("connection refused".into()))
        );
        assert_eq!(outcome.exit_code(), 1);
        assert_eq!(
            outcome.stderr(),
            Some("tinshell-route: connection refused\n".to_string())
        );
    }
}
