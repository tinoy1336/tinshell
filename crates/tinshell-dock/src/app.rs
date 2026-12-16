//! Dock app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use tinshell_applets::Backend;

use crate::commands;
use crate::config;
use crate::state::DockState;

/// One dock instance: config, runtime state, applet backend and command
/// registry.
pub struct DockApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: DockState,
    pub backend: Backend,
}

impl DockApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "dock accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let state = DockState::open(&env.paths);
        Ok(Self {
            env,
            config,
            state,
            backend: Backend::new(),
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("dock");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }
}

impl ConfigApp for DockApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
