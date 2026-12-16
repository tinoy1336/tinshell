//! tablet applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct TabletDomain;

impl Domain for TabletDomain {
    fn name(&self) -> &'static str {
        "tablet"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "onTabletChange",
            "startTabletWatchdog",
            "setTabletOverride",
            "tabletInfo",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("tablet", member);
        }
        pending(&format!("tablet.{member}"))
    }
}
