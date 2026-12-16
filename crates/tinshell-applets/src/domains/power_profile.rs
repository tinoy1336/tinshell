//! power-profile applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct PowerProfileDomain;

impl Domain for PowerProfileDomain {
    fn name(&self) -> &'static str {
        "power-profile"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "profileStore.path",
            "profileStore.get",
            "profileStore.ready",
            "profileStore.set",
            "profileStore.reload",
            "profileStore.dump",
            "readProfile",
            "writeProfile",
            "onProfileChanged",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("power-profile", member);
        }
        pending(&format!("power-profile.{member}"))
    }
}
