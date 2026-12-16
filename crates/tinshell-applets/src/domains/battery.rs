//! battery applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct BatteryDomain;

impl Domain for BatteryDomain {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "batteryColour",
            "chargeThresholdStore.path",
            "chargeThresholdStore.get",
            "chargeThresholdStore.ready",
            "chargeThresholdStore.set",
            "chargeThresholdStore.reload",
            "chargeThresholdStore.dump",
            "pluggedSinceStore.path",
            "pluggedSinceStore.get",
            "pluggedSinceStore.ready",
            "pluggedSinceStore.set",
            "pluggedSinceStore.reload",
            "pluggedSinceStore.dump",
            "batteryState",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("battery", member);
        }
        pending(&format!("battery.{member}"))
    }
}
