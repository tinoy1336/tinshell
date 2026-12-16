//! Files app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::preview::PreviewPaneState;
use crate::state::FilesState;
use crate::window::FilesWindowSpec;

/// One files browser instance: config, view state and open windows.
pub struct FilesApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: FilesState,
    pub windows: Vec<FilesWindowSpec>,
    pub preview: PreviewPaneState,
}

impl FilesApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "files accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let state = FilesState::for_paths(&env.paths);
        Ok(Self {
            env,
            config,
            state,
            windows: Vec::new(),
            preview: PreviewPaneState::default(),
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("files");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn show_hidden(&self) -> bool {
        self.state.show_hidden(&self.config)
    }

    pub fn mount_lazy(&mut self) -> Result<(), String> {
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        self.windows.clear();
        self.preview = PreviewPaneState::default();
    }
}

impl ConfigApp for FilesApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
