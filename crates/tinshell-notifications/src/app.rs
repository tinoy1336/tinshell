//! Notifications app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::notifd::NotificationStore;
use crate::state::NotificationsState;

/// One notifications app instance.
pub struct NotificationsApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: NotificationsState,
    pub store: NotificationStore,
    pub centre_visible: bool,
}

impl NotificationsApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "notifications accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        Ok(Self {
            config: config::open(&env.paths),
            state: NotificationsState::open(&env.paths),
            env,
            store: NotificationStore::new(),
            centre_visible: false,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("notifications");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    pub fn dnd(&self) -> bool {
        self.state.dnd_enabled()
    }

    pub fn set_dnd(&mut self, enabled: bool) {
        self.state.set_dnd_enabled(enabled);
    }
}

impl ConfigApp for NotificationsApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
