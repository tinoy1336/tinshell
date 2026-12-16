//! Clipboard app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::store::ClipboardStore;

/// One clipboard instance.
pub struct ClipboardApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub store: ClipboardStore,
    pub visible: bool,
    pub capture_enabled: bool,
}

impl ClipboardApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "clipboard accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let capture_enabled = config
            .get("capture")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        Ok(Self {
            store: ClipboardStore::new(&env.paths.clipboard_dir),
            config,
            env,
            visible: false,
            capture_enabled,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("clipboard");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }
}

impl ConfigApp for ClipboardApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
