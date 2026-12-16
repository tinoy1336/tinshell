//! Polkit app state and mount entry.

use std::sync::Arc;

use tinshell_app::{AppEnv, AppError, CommandRegistry};
use tinshell_paths::Deployment;
use tinshell_services::ServiceNames;

use crate::agent::{AgentError, AgentShared, AgentState, AuthorityClient};
use crate::commands;
use crate::dbus::bus::BusConnection;
use crate::log::AgentLog;
use crate::service::{
    AgentBackends, AgentRuntime, DbusAuthority, prepare_session, register_with_retry,
    unregister_agent,
};

/// One polkit agent instance.
pub struct PolkitApp {
    pub env: AppEnv,
    pub names: ServiceNames,
    shared: Arc<AgentShared>,
    backends: AgentBackends,
    runtime: Option<AgentRuntime>,
}

impl PolkitApp {
    /// Mount the polkit app with production backends. No bus or system
    /// command runs until [`PolkitApp::start_agent`] is called.
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let backends = AgentBackends::production(&env);
        Self::mount_with_backends(env, args, backends)
    }

    /// Mount with explicit backends for tests and custom hosts.
    pub fn mount_with_backends(
        env: AppEnv,
        args: &[String],
        backends: AgentBackends,
    ) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "polkit accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let names = env.identity.service_names().clone();
        let log = AgentLog::file(env.paths.debug_log_path("polkit"));
        let shared = Arc::new(AgentShared::with_log(log));
        Ok(Self {
            env,
            names,
            shared,
            backends,
            runtime: None,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("polkit");
        commands::register(&mut registry);
        registry
    }

    pub fn state(&self) -> AgentState {
        self.shared.snapshot()
    }

    /// Connect the system bus, start the agent loop and register the agent.
    pub fn start_agent(&mut self) -> Result<(), AgentError> {
        if self.runtime.is_some() {
            return Ok(());
        }
        if !system_bus_allowed(self.env.paths.deployment, &|key| std::env::var(key).ok()) {
            self.shared
                .log
                .log("development instance refuses live system bus registration");
            return Err(AgentError::DevelopmentBusDenied);
        }
        let (bus, incoming) = match BusConnection::connect_system() {
            Ok(connection) => connection,
            Err(error) => {
                self.shared
                    .log
                    .log(&format!("system bus failed: {error} - agent disabled"));
                return Err(AgentError::Bus(error.to_string()));
            }
        };
        let bus = Arc::new(bus);
        let runtime = AgentRuntime::start(
            self.shared.clone(),
            self.backends.clone(),
            self.names.clone(),
            bus.clone(),
            incoming,
        )?;
        self.runtime = Some(runtime);
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bus_connected = true;
        let authority: Arc<dyn AuthorityClient> =
            Arc::new(DbusAuthority::new(bus, self.names.clone()));
        *self
            .shared
            .authority
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(authority);
        self.shared.log.log(&format!(
            "agent object exported at {}",
            self.names.polkit_agent_path
        ));
        self.finish_startup();
        Ok(())
    }

    /// Start with an injected authority client when the caller owns the bus.
    pub fn start_with_authority(
        &mut self,
        authority: Arc<dyn AuthorityClient>,
    ) -> Result<(), AgentError> {
        *self
            .shared
            .authority
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(authority);
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bus_connected = true;
        self.finish_startup();
        Ok(())
    }

    fn finish_startup(&mut self) {
        let locale = self.backends.locale.clone();
        match prepare_session(&self.shared, &self.backends) {
            Some(session_id) => {
                let log = self.shared.log.clone();
                match register_with_retry(&self.shared, &self.names, &log) {
                    Ok(_) => log.log(&format!(
                        "registered with polkitd (subject=unix-session:{session_id}, locale={locale})"
                    )),
                    Err(error) => log.log(&format!("registration failed: {error}")),
                }
            }
            None => {
                self.shared
                    .log
                    .log("could not resolve a valid session id - agent NOT registered");
            }
        }
    }

    pub fn register_agent(&self) -> Result<String, AgentError> {
        let log = self.shared.log.clone();
        register_with_retry(&self.shared, &self.names, &log)
    }

    pub fn unregister_agent(&self) -> Result<(), AgentError> {
        unregister_agent(&self.shared, &self.names)
    }

    pub fn stop_agent(&mut self) {
        if let Some(mut runtime) = self.runtime.take() {
            runtime.shutdown();
        }
    }

    pub(crate) fn lock_state(&self) -> std::sync::MutexGuard<'_, AgentState> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for PolkitApp {
    fn drop(&mut self) {
        self.stop_agent();
    }
}

/// Production runs may register on the system bus. Development runs refuse it
/// unless the explicit override is set, so a live shell's agent slot stays
/// untouched.
fn system_bus_allowed<F: Fn(&str) -> Option<String>>(deployment: Deployment, lookup: &F) -> bool {
    deployment == Deployment::Production
        || lookup("TINSHELL_POLKIT_ALLOW_SYSTEM_BUS").as_deref() == Some("1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_bus_registration_requires_explicit_override() {
        assert!(!system_bus_allowed(Deployment::Development, &|_| None));
        assert!(!system_bus_allowed(Deployment::Development, &|_| Some(
            "0".to_string()
        )));
        assert!(system_bus_allowed(Deployment::Development, &|key| (key
            == "TINSHELL_POLKIT_ALLOW_SYSTEM_BUS")
            .then(|| "1".to_string())));
        assert!(system_bus_allowed(Deployment::Production, &|_| None));
    }
}
