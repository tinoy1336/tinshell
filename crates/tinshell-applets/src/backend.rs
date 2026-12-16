//! Domain registry behind the `applets` namespace and socket.

use std::collections::BTreeMap;

use serde_json::Value;
use tinshell_ipc::applets::{AppletEnvelope, AppletError, AppletErrorKind};

use crate::domains::{self, Domain};

/// Registry of OS-domain providers in one process.
pub struct Backend {
    domains: BTreeMap<String, Box<dyn Domain>>,
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend {
    /// Build a backend with every domain module registered.
    pub fn new() -> Self {
        let mut domains: BTreeMap<String, Box<dyn Domain>> = BTreeMap::new();
        domains::register_all(&mut domains);
        Self { domains }
    }

    /// Domain names in registration order.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.domains.values().map(|domain| domain.name()).collect();
        names.sort_unstable();
        names
    }

    /// True when `domain` is registered.
    pub fn has_domain(&self, domain: &str) -> bool {
        self.domains.contains_key(domain)
    }

    /// Registered members for one domain.
    pub fn members(&self, domain: &str) -> Option<&'static [&'static str]> {
        self.domains.get(domain).map(|entry| entry.members())
    }

    /// Dispatch one member call and wrap the result in the applet envelope.
    pub fn call(&mut self, domain: &str, member: &str, args: &[Value]) -> AppletEnvelope {
        let Some(entry) = self.domains.get_mut(domain) else {
            return envelope_err(
                AppletErrorKind::UnknownPath,
                format!("unknown domain: {domain}"),
            );
        };
        if !entry.members().contains(&member) {
            return envelope_err(
                AppletErrorKind::UnknownPath,
                format!("unknown member: {domain}.{member}"),
            );
        }
        match entry.call(member, args) {
            Ok(value) => AppletEnvelope::ok(value),
            Err(error) => AppletEnvelope::Error(error),
        }
    }
}

fn envelope_err(kind: AppletErrorKind, message: String) -> AppletEnvelope {
    AppletEnvelope::Error(AppletError { kind, message })
}
