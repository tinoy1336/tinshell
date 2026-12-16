//! Launcher app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::state::LauncherState;

/// One launcher instance.
pub struct LauncherApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: LauncherState,
    pub visible: bool,
    pub emoji_mode: bool,
}

impl LauncherApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "launcher accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        Ok(Self {
            config: config::open(&env.paths),
            state: LauncherState::open(&env.paths),
            env,
            visible: false,
            emoji_mode: false,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("launcher");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }
}

impl ConfigApp for LauncherApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
