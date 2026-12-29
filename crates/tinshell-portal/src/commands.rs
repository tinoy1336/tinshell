//! Portal command surface.

use tinshell_app::CommandRegistry;
use tinshell_ipc::Reply;

use crate::app::PortalApp;

/// Command paths under `portal`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
];

pub fn register(registry: &mut CommandRegistry<PortalApp>) {
    registry.register(&["ping"], ping);
}

fn ping(app: &mut PortalApp, _args: &[String]) -> Reply {
    Reply::text(format!("pong (impl name {})", app.impl_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> PortalApp {
        let dir = std::env::temp_dir().join(format!("tinshell-portal-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = tinshell_test_support::paths_at(&dir);
        PortalApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("portal", "portal"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn ping_names_impl_bus_and_config_defaults_load() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("portal", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["portal".into(), "ping".into()]),
            Reply::text("pong (impl name org.tinshell.v2dev.portal.portal)")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "portal".into(),
                    "config".into(),
                    "get".into(),
                    "window.defaultWidth".into()
                ]
            ),
            Reply::Json {
                value: serde_json::json!(630)
            }
        );
    }
}
