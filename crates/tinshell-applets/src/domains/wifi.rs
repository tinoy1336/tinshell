//! wifi applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct WifiDomain;

impl Domain for WifiDomain {
    fn name(&self) -> &'static str {
        "wifi"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "wifiStatus",
            "activeWifiSsid",
            "subscribeWifiStatus",
            "setWifiEnabled",
            "scanWifiNetworks",
            "connectWifi",
            "rescanWifi",
            "savedSsidList",
            "forgetWifiNetwork",
            "disconnectWifi",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("wifi", member);
        }
        pending(&format!("wifi.{member}"))
    }
}
