//! bluetooth applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct BluetoothDomain;

impl Domain for BluetoothDomain {
    fn name(&self) -> &'static str {
        "bluetooth"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "bluetoothEnabledStore.path",
            "bluetoothEnabledStore.get",
            "bluetoothEnabledStore.ready",
            "bluetoothEnabledStore.set",
            "bluetoothEnabledStore.reload",
            "bluetoothEnabledStore.dump",
            "isBluetoothEnabled",
            "setBluetoothEnabled",
            "bluetoothStatus",
            "subscribeBluetoothStatus",
            "adapterExists",
            "listBluetoothDevices",
            "adapterDiscovering",
            "startDiscovery",
            "stopDiscovery",
            "connectDevice",
            "disconnectDevice",
            "removeDevice",
            "pairDevice",
            "registerAgent",
            "unregisterAgent",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("bluetooth", member);
        }
        pending(&format!("bluetooth.{member}"))
    }
}
