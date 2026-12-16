//! media-window applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct MediaWindowDomain;

impl Domain for MediaWindowDomain {
    fn name(&self) -> &'static str {
        "media-window"
    }

    fn members(&self) -> &'static [&'static str] {
        &["findMediaWindow"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("media-window", member);
        }
        pending(&format!("media-window.{member}"))
    }
}
