//! Promptd app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;

/// One promptd instance with its reused dialog window.
pub struct PromptdApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub open: bool,
    pub prompt: Option<String>,
}

impl PromptdApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "promptd accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        Ok(Self {
            config: config::open(&env.paths),
            env,
            open: false,
            prompt: None,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("promptd");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }
}

impl ConfigApp for PromptdApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
