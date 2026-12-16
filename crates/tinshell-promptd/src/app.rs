//! Promptd app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::backend::{PromptBackend, UnavailableBackend};
use crate::commands;
use crate::config;

/// One promptd instance with its reused dialog frontend.
pub struct PromptdApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub backend: Box<dyn PromptBackend>,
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
            backend: Box::new(UnavailableBackend),
        })
    }

    /// Replace the dialog frontend.
    pub fn set_backend(&mut self, backend: impl PromptBackend + 'static) {
        self.backend = Box::new(backend);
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
