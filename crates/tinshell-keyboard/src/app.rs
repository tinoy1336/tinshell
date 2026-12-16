//! Keyboard app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::state::KeyboardState;

/// One keyboard app instance. The `enabled` gate is read once at mount.
pub struct KeyboardApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: KeyboardState,
    pub enabled: bool,
    pub visible: bool,
    pub shift: bool,
    pub caps: bool,
    pub tablet_override: Option<bool>,
}

impl KeyboardApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "keyboard accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let enabled = config
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(config::enabled_default());
        Ok(Self {
            config,
            state: KeyboardState::open(&env.paths),
            env,
            enabled,
            visible: false,
            shift: false,
            caps: false,
            tablet_override: None,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("keyboard");
        if !self.enabled {
            registry.register(&[], disabled_stub);
            return registry;
        }
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn show_mode(&self) -> &str {
        self.config
            .get("showMode")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("hide")
    }
}

fn disabled_stub(_app: &mut KeyboardApp, _args: &[String]) -> tinshell_ipc::Reply {
    tinshell_ipc::Reply::text("keyboard: disabled (keyboard.enabled=false)")
}

impl ConfigApp for KeyboardApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
