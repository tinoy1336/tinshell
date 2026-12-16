//! cpu applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct CpuDomain;

impl Domain for CpuDomain {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn members(&self) -> &'static [&'static str] {
        &["cpuUtilization", "cpuTemperature", "ramUtilization"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("cpu", member);
        }
        pending(&format!("cpu.{member}"))
    }
}
