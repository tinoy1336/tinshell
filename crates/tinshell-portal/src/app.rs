//! Portal app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;

/// One portal backend instance.
pub struct PortalApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub chooser_open: bool,
}

impl PortalApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "portal accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        Ok(Self {
            config: config::open(&env.paths),
            env,
            chooser_open: false,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("portal");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }

    /// Impl bus name owned by this process.
    pub fn impl_name(&self) -> &str {
        &self.env.identity.service_names().portal_backend_bus
    }
}

impl ConfigApp for PortalApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
