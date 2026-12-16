//! tlp applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct TlpDomain;

impl Domain for TlpDomain {
    fn name(&self) -> &'static str {
        "tlp"
    }

    fn members(&self) -> &'static [&'static str] {
        &["tlpProfile", "tlpProfileColour"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("tlp", member);
        }
        pending(&format!("tlp.{member}"))
    }
}
