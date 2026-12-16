//! Greeter app entry: config, run mode and commands.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp};
use tinshell_config::ConfigStore;
use tinshell_ipc::Reply;

use crate::config;
use crate::mode::RunMode;

/// One greeter process: config, run mode and resolved paths.
pub struct GreeterApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub mode: RunMode,
}

impl GreeterApp {
    pub fn mount(env: AppEnv, mode: RunMode, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "greeter accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        Ok(Self { env, config, mode })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("greeter");
        registry.register(&["ping"], ping);
        registry.register(&["debug", "build"], debug_build);
        registry
    }

    pub fn dock_config(&self) -> Option<ConfigStore> {
        config::dock_config_view(&self.env.paths)
    }

    pub fn product_label(&self) -> &'static str {
        self.mode.product_label()
    }
}

fn ping(_app: &mut GreeterApp, _args: &[String]) -> Reply {
    Reply::text("pong")
}

fn debug_build(app: &mut GreeterApp, _args: &[String]) -> Reply {
    Reply::text(format!("product: {}", app.product_label()))
}

impl ConfigApp for GreeterApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_app::AppIdentity;
    use tinshell_paths::Paths;

    fn env() -> AppEnv {
        let dir = std::env::temp_dir().join(format!("tinshell-greeter-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let map = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        let paths = Paths::resolve(&map).unwrap();
        AppEnv {
            identity: AppIdentity::development("greeter", "greeter"),
            paths,
        }
    }

    #[test]
    fn greeter_registers_ping_and_build_report() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount(environment, RunMode::PreviewLogin, &[]).unwrap();
        let registry = app.register_commands();
        assert!(registry.has_route("greeter", &["ping"]));
        assert!(registry.has_route("greeter", &["debug", "build"]));
        assert_eq!(
            registry.invoke(&mut app, &["greeter".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &["greeter".into(), "debug".into(), "build".into()]
            ),
            Reply::text("product: preview")
        );
        assert!(GreeterApp::mount(env(), RunMode::Login, &["extra".into()]).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
