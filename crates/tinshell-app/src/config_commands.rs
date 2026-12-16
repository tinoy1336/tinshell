//! Shared `<app> config get|set|reload|all` handlers.

use tinshell_config::ConfigStore;
use tinshell_ipc::{ErrorKind, Reply};

use crate::commands::CommandRegistry;

/// App state that owns a config store for the shared config commands.
pub trait ConfigApp {
    fn config_store(&self) -> &ConfigStore;
    fn config_store_mut(&mut self) -> &mut ConfigStore;
}

/// Register `config get`, `config set` and `config reload`, plus `config all`
/// when `include_all` is set.
pub fn register_config_commands<S: ConfigApp>(
    registry: &mut CommandRegistry<S>,
    include_all: bool,
) {
    registry.register(&["config", "get"], config_get::<S>);
    registry.register(&["config", "set"], config_set::<S>);
    registry.register(&["config", "reload"], config_reload::<S>);
    if include_all {
        registry.register(&["config", "all"], config_all::<S>);
    }
}

fn config_get<S: ConfigApp>(state: &mut S, args: &[String]) -> Reply {
    let Some(path) = args.first() else {
        return Reply::error(ErrorKind::Usage, "usage: config get <dotted.path>");
    };
    if args.len() > 1 {
        return Reply::error(ErrorKind::Usage, "usage: config get <dotted.path>");
    }
    match state.config_store().get(path) {
        Some(value) => Reply::json(value.clone()),
        None => Reply::error(ErrorKind::UnknownPath, format!("unknown path: {path}")),
    }
}

fn config_set<S: ConfigApp>(state: &mut S, args: &[String]) -> Reply {
    if args.len() < 2 {
        return Reply::error(ErrorKind::Usage, "usage: config set <dotted.path> <value>");
    }
    let path = &args[0];
    let raw = args[1..].join(" ");
    let existing = state.config_store().get(path).cloned();
    let value = tinshell_config::coerce_array_aware_value(existing.as_ref(), &raw);
    match state.config_store_mut().set(path, value) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error.to_string()),
    }
}

fn config_reload<S: ConfigApp>(state: &mut S, _args: &[String]) -> Reply {
    match state.config_store_mut().reload() {
        Ok(()) => Reply::text("reloaded"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error.message),
    }
}

fn config_all<S: ConfigApp>(state: &mut S, _args: &[String]) -> Reply {
    Reply::json(state.config_store().all().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_config::{ConfigStore, Schema};

    struct Demo {
        config: ConfigStore,
    }

    impl ConfigApp for Demo {
        fn config_store(&self) -> &ConfigStore {
            &self.config
        }
        fn config_store_mut(&mut self) -> &mut ConfigStore {
            &mut self.config
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-app-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("demo.json")
    }

    fn demo_state(path: std::path::PathBuf) -> Demo {
        let schema = Schema::from_json(
            r#"{
              "type": "object",
              "properties": {
                "size": {"type": "integer", "minimum": 0},
                "names": {"type": "array", "items": {"type": "string"}}
              },
              "additionalProperties": false
            }"#,
        )
        .unwrap();
        Demo {
            config: ConfigStore::new(path, schema, json!({"size": 10, "names": []})),
        }
    }

    #[test]
    fn config_get_set_reload_and_all_round_trip() {
        let path = scratch("roundtrip");
        let mut state = demo_state(path.clone());
        let mut registry = CommandRegistry::new("demo");
        register_config_commands(&mut registry, true);

        assert_eq!(
            registry.invoke(
                &mut state,
                &["demo".into(), "config".into(), "get".into(), "size".into()]
            ),
            Reply::json(json!(10))
        );
        assert_eq!(
            registry.invoke(
                &mut state,
                &[
                    "demo".into(),
                    "config".into(),
                    "set".into(),
                    "size".into(),
                    "42".into()
                ]
            ),
            Reply::text("ok")
        );
        assert_eq!(
            registry.invoke(
                &mut state,
                &["demo".into(), "config".into(), "get".into(), "size".into()]
            ),
            Reply::json(json!(42))
        );
        assert_eq!(
            registry.invoke(
                &mut state,
                &["demo".into(), "config".into(), "reload".into()]
            ),
            Reply::text("reloaded")
        );
        let all = registry.invoke(&mut state, &["demo".into(), "config".into(), "all".into()]);
        assert_eq!(all, Reply::json(json!({"size": 42, "names": []})));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn config_errors_preserve_usage_and_unknown_path_kinds() {
        let path = scratch("errors");
        let mut state = demo_state(path.clone());
        let mut registry = CommandRegistry::new("demo");
        register_config_commands(&mut registry, false);
        let usage = registry.invoke(&mut state, &["demo".into(), "config".into(), "get".into()]);
        assert!(matches!(
            usage,
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let unknown = registry.invoke(
            &mut state,
            &[
                "demo".into(),
                "config".into(),
                "get".into(),
                "missing".into(),
            ],
        );
        assert!(matches!(
            unknown,
            Reply::Error {
                error: ErrorKind::UnknownPath,
                ..
            }
        ));
        let all_missing =
            registry.invoke(&mut state, &["demo".into(), "config".into(), "all".into()]);
        assert!(matches!(
            all_missing,
            Reply::Error {
                error: ErrorKind::UnknownCommand,
                ..
            }
        ));
        let _ = std::fs::remove_file(path);
    }
}
