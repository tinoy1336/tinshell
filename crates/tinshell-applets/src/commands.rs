//! Registration of the `applets` command namespace.

use serde_json::Value;
use tinshell_app::CommandRegistry;
use tinshell_ipc::Reply;
use tinshell_ipc::applets::{AppletEnvelope, AppletErrorKind};

use crate::backend::Backend;

/// Dispatch one `applets <domain> <member> [json-arg...]` argv.
pub fn dispatch(backend: &mut Backend, args: &[String]) -> Reply {
    let Some(domain) = args.first() else {
        return Reply::error(
            tinshell_ipc::ErrorKind::Usage,
            "usage: applets <domain> <member> [json-arg]",
        );
    };
    let Some(member) = args.get(1) else {
        return Reply::error(
            tinshell_ipc::ErrorKind::Usage,
            "usage: applets <domain> <member> [json-arg]",
        );
    };
    let mut parsed = Vec::new();
    for raw in &args[2..] {
        match serde_json::from_str::<Value>(raw) {
            Ok(value) => parsed.push(value),
            Err(error) => {
                return envelope_reply(AppletEnvelope::error(
                    AppletErrorKind::BadArg,
                    format!("argument is not JSON: {error}"),
                ));
            }
        }
    }
    let envelope = backend.call(domain, member, &parsed);
    envelope_reply(envelope)
}

fn envelope_reply(envelope: AppletEnvelope) -> Reply {
    match serde_json::to_value(&envelope) {
        Ok(value) => Reply::json(value),
        Err(error) => Reply::error(tinshell_ipc::ErrorKind::Internal, error.to_string()),
    }
}

/// Handler for a [`CommandRegistry<Backend>`] entry at the namespace root.
pub fn handle_applets(backend: &mut Backend, args: &[String]) -> Reply {
    dispatch(backend, args)
}

/// Register the `applets` namespace on a backend-owned registry.
pub fn register(registry: &mut CommandRegistry<Backend>) {
    registry.register_namespace("applets");
    registry.register_in("applets", &[], handle_applets);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applets_dispatch_returns_structured_envelopes() {
        let mut backend = Backend::new();
        let reply = dispatch(&mut backend, &["volume".into(), "volumeState".into()]);
        match reply {
            Reply::Json { value } => {
                assert_eq!(value["ok"], true);
                assert!(value["value"].is_object());
            }
            other => panic!("expected json envelope, got {other:?}"),
        }
        let unknown = dispatch(&mut backend, &["volume".into(), "nope".into()]);
        match unknown {
            Reply::Json { value } => {
                assert_eq!(value["ok"], false);
                assert_eq!(value["error"]["kind"], "unknown-path");
            }
            other => panic!("expected json envelope, got {other:?}"),
        }
    }

    #[test]
    fn dispatch_answers_bad_arguments_as_bad_arg_envelopes() {
        let mut backend = Backend::new();
        let reply = dispatch(
            &mut backend,
            &["volume".into(), "setVolume".into(), "not-json".into()],
        );
        match reply {
            Reply::Json { value } => {
                assert_eq!(value["ok"], false);
                assert_eq!(value["error"]["kind"], "bad-arg");
            }
            other => panic!("expected json envelope, got {other:?}"),
        }
        let missing_member = dispatch(&mut backend, &["volume".into()]);
        assert!(matches!(
            missing_member,
            Reply::Error {
                error: tinshell_ipc::ErrorKind::Usage,
                ..
            }
        ));
    }

    #[test]
    fn register_installs_the_applets_root_handler() {
        let mut registry = CommandRegistry::new("dock");
        register(&mut registry);
        assert!(registry.namespaces().contains(&"applets".to_string()));
        assert!(registry.has_route("applets", &[]));
    }

    #[test]
    fn backend_covers_all_parity_domains() {
        let backend = Backend::new();
        for name in [
            "battery",
            "bluetooth",
            "brightness",
            "cpu",
            "fs",
            "keyboard",
            "media-window",
            "mpris",
            "network",
            "notifications",
            "power",
            "power-profile",
            "power-supply-events",
            "screengrab",
            "screengrab-naming",
            "system",
            "tablet",
            "tlp",
            "volume",
            "wifi",
            "workspaces",
        ] {
            assert!(backend.has_domain(name), "missing domain {name}");
        }
        assert_eq!(backend.names().len(), 21);
        assert_eq!(backend.members("volume").unwrap().len(), 4);
    }
}
