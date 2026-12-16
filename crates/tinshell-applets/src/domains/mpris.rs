//! mpris applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct MprisDomain;

impl Domain for MprisDomain {
    fn name(&self) -> &'static str {
        "mpris"
    }

    fn members(&self) -> &'static [&'static str] {
        &["mprisState", "playPause", "next", "previous"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("mpris", member);
        }
        pending(&format!("mpris.{member}"))
    }
}
