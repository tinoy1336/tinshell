//! Polkit app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry};
use tinshell_services::ServiceNames;

use crate::agent::AgentState;
use crate::commands;

/// One polkit agent instance.
pub struct PolkitApp {
    pub env: AppEnv,
    pub agent: AgentState,
    pub names: ServiceNames,
}

impl PolkitApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "polkit accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let names = env.identity.service_names().clone();
        Ok(Self {
            env,
            agent: AgentState::new(),
            names,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("polkit");
        commands::register(&mut registry);
        registry
    }
}
