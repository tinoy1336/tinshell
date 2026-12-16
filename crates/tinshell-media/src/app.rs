//! Media app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::active::ActiveMedia;
use crate::commands;
use crate::config;
use crate::window::MediaWindowSpec;

/// One media instance: config, active transport pointer and open windows.
pub struct MediaApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub active: ActiveMedia,
    pub windows: Vec<MediaWindowSpec>,
}

impl MediaApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "media accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        Ok(Self {
            env,
            config,
            active: ActiveMedia::new(),
            windows: Vec::new(),
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("media");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn mount_lazy(&mut self) -> Result<(), String> {
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        self.windows.clear();
        self.active = ActiveMedia::new();
    }
}

impl ConfigApp for MediaApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
