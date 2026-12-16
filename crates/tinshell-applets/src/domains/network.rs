//! network applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct NetworkDomain;

impl Domain for NetworkDomain {
    fn name(&self) -> &'static str {
        "network"
    }

    fn members(&self) -> &'static [&'static str] {
        &["netState"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("network", member);
        }
        pending(&format!("network.{member}"))
    }
}
