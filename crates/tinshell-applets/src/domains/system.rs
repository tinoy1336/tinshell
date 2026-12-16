//! system applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct SystemDomain;

impl Domain for SystemDomain {
    fn name(&self) -> &'static str {
        "system"
    }

    fn members(&self) -> &'static [&'static str] {
        &["gpuColour", "systemUptime", "systemTick"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("system", member);
        }
        pending(&format!("system.{member}"))
    }
}
