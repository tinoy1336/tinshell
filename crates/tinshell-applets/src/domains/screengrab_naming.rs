//! screengrab-naming applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct ScreengrabNamingDomain;

impl Domain for ScreengrabNamingDomain {
    fn name(&self) -> &'static str {
        "screengrab-naming"
    }

    fn members(&self) -> &'static [&'static str] {
        &[]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("screengrab-naming", member);
        }
        pending(&format!("screengrab-naming.{member}"))
    }
}
