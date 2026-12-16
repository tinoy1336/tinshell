//! brightness applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct BrightnessDomain;

impl Domain for BrightnessDomain {
    fn name(&self) -> &'static str {
        "brightness"
    }

    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("brightness", member);
        }
        pending(&format!("brightness.{member}"))
    }
}
