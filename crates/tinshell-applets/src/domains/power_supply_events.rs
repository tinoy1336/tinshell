//! power-supply-events applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct PowerSupplyEventsDomain;

impl Domain for PowerSupplyEventsDomain {
    fn name(&self) -> &'static str {
        "power-supply-events"
    }

    fn members(&self) -> &'static [&'static str] {
        &["onPowerSupplyEvent"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("power-supply-events", member);
        }
        pending(&format!("power-supply-events.{member}"))
    }
}
