//! Annotate app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::state::AnnotateState;
use crate::window::AnnotateWindowSpec;

/// One annotate instance: config, colour history and open editor windows.
pub struct AnnotateApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: AnnotateState,
    pub editors: Vec<AnnotateWindowSpec>,
}

impl AnnotateApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "annotate accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let state = AnnotateState::for_paths(&env.paths);
        Ok(Self {
            env,
            config,
            state,
            editors: Vec::new(),
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("annotate");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn mount_lazy(&mut self) -> Result<(), String> {
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        self.editors.clear();
    }
}

impl ConfigApp for AnnotateApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
