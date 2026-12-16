//! volume applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct VolumeDomain;

impl Domain for VolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn members(&self) -> &'static [&'static str] {
        &["sinkReady", "volumeState", "setVolume", "setMuted"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("volume", member);
        }
        pending(&format!("volume.{member}"))
    }
}
