//! power applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct PowerDomain;

impl Domain for PowerDomain {
    fn name(&self) -> &'static str {
        "power"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "executePowerAction",
            "isInhibitActive",
            "restoreInhibitState",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("power", member);
        }
        pending(&format!("power.{member}"))
    }
}
