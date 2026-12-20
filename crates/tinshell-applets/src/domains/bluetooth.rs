//! Bluetooth applet backend domain.
//!
//! BlueZ does not remember adapter power across reboots, so the user's choice
//! is persisted in the `bluetooth` state store and re-applied when the applet
//! starts. Device enumeration lists the same rows in the same menu order.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_paths::{Paths, SystemEnv};
use tinshell_state::{StateKey, StateStore};

use super::fs::run_bounded;
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, unknown};

pub const BLUEZ: &str = "org.bluez";
pub const BLUEZ_ROOT: &str = "/org/bluez";
pub const ADAPTER_PATH: &str = "/org/bluez/hci0";
pub const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
pub const DEVICE_IFACE: &str = "org.bluez.Device1";
pub const AGENT_PATH: &str = "/org/bluez/ags_agent";
pub const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
pub const AGENT_CAPABILITY: &str = "NoInputNoOutput";
pub const STORE_APP: &str = "bluetooth";
pub const STORE_KEY: &str = "bluetoothEnabled";

pub const AGENT_XML: &str = r#"<node>
  <interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="Cancel"/>
    <method name="RequestPinCode"><arg type="o" direction="in" name="device"/><arg type="s" direction="out"/></method>
    <method name="DisplayPinCode"><arg type="o" direction="in" name="device"/><arg type="s" direction="in" name="pincode"/></method>
    <method name="RequestPasskey"><arg type="o" direction="in" name="device"/><arg type="u" direction="out"/></method>
    <method name="DisplayPasskey"><arg type="o" direction="in" name="device"/><arg type="u" direction="in" name="passkey"/><arg type="q" direction="in" name="entered"/></method>
    <method name="RequestConfirmation"><arg type="o" direction="in" name="device"/><arg type="u" direction="in" name="passkey"/></method>
    <method name="RequestAuthorization"><arg type="o" direction="in" name="device"/></method>
    <method name="AuthorizeService"><arg type="o" direction="in" name="device"/><arg type="s" direction="in" name="uuid"/></method>
  </interface>
</node>"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothStatus {
    pub enabled: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothDevice {
    pub path: String,
    pub name: String,
    pub address: String,
    pub connected: bool,
    pub paired: bool,
    pub trusted: bool,
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothActionResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BluetoothActionResult {
    pub fn ok() -> Self {
        Self {
            ok: true,
            error: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(message.into()),
        }
    }
}

/// 1 for a name that is empty, a colon/dash/dot MAC, or a bare hex blob.
pub fn mac_only_name(name: &str) -> u8 {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return 1;
    }
    let bytes = trimmed.as_bytes();
    let is_hex = |byte: u8| byte.is_ascii_hexdigit();
    if bytes.len() == 17 {
        let mut valid = true;
        for index in 0..6 {
            let base = index * 3;
            if !is_hex(bytes[base]) || !is_hex(bytes[base + 1]) {
                valid = false;
                break;
            }
            if index < 5 && !matches!(bytes[base + 2], b':' | b'-' | b'.') {
                valid = false;
                break;
            }
        }
        if valid {
            return 1;
        }
    }
    if bytes.len() >= 6 && bytes.iter().all(|byte| is_hex(*byte)) {
        return 1;
    }
    0
}

/// Device ordering: named devices first, then connected, then paired, then
/// alphabetical by name.
pub fn sort_devices(devices: &mut [BluetoothDevice]) {
    devices.sort_by(|a, b| {
        mac_only_name(&a.name)
            .cmp(&mac_only_name(&b.name))
            .then_with(|| rank(b).cmp(&rank(a)))
            .then_with(|| {
                let left = a.name.to_lowercase();
                let right = b.name.to_lowercase();
                left.cmp(&right).then_with(|| a.name.cmp(&b.name))
            })
    });
}

fn rank(device: &BluetoothDevice) -> u8 {
    if device.connected {
        2
    } else if device.paired {
        1
    } else {
        0
    }
}

/// Strip the GDBus error prefix from a BlueZ call failure message.
pub fn clean_dbus_error(message: &str) -> String {
    let text = message
        .trim()
        .strip_prefix("Call failed: ")
        .unwrap_or(message.trim());
    if let Some(rest) = text.strip_prefix("GDBus.Error:") {
        if let Some(colon) = rest.find(':') {
            return rest[colon + 1..].trim_start().to_string();
        }
        return rest.to_string();
    }
    if text.starts_with("org.bluez.Error.")
        && let Some(colon) = text.find(": ")
    {
        return text[colon + 2..].to_string();
    }
    text.to_string()
}

/// Operations against BlueZ behind the bluetooth domain.
pub trait BluetoothProvider: Send {
    fn adapter_exists(&mut self) -> bool;
    fn is_enabled(&mut self) -> bool;
    fn set_enabled(&mut self, on: bool);
    fn any_connected(&mut self) -> bool;
    fn list_devices(&mut self) -> Vec<BluetoothDevice>;
    fn adapter_discovering(&mut self) -> bool;
    fn start_discovery(&mut self) -> BluetoothActionResult;
    fn stop_discovery(&mut self) -> BluetoothActionResult;
    fn connect_device(&mut self, path: &str) -> BluetoothActionResult;
    fn disconnect_device(&mut self, path: &str) -> BluetoothActionResult;
    fn remove_device(&mut self, path: &str) -> BluetoothActionResult;
    fn pair_device(&mut self, path: &str) -> BluetoothActionResult;
    fn register_agent(&mut self);
    fn unregister_agent(&mut self);
}

fn busctl_json(args: &[&str]) -> Option<Value> {
    let output = run_bounded("busctl", args, 2000).ok()?;
    if !output.success {
        return None;
    }
    serde_json::from_str(&output.stdout).ok()
}

fn managed_objects() -> Value {
    busctl_json(&[
        "call",
        "--json=short",
        BLUEZ,
        "/",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
    ])
    .and_then(|reply| reply.get("data").and_then(|data| data.get(0)).cloned())
    .unwrap_or_else(|| json!({}))
}

fn interface<'a>(objects: &'a Value, path: &str, iface: &str) -> Option<&'a Value> {
    objects.get(path)?.get(iface)
}

fn prop_value<'a>(iface: &'a Value, key: &str) -> Option<&'a Value> {
    iface.get(key)?.get("data")
}

fn prop_str(iface: &Value, key: &str) -> String {
    prop_value(iface, key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn prop_bool(iface: &Value, key: &str) -> bool {
    prop_value(iface, key)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Parse BlueZ managed objects into the device list, sorted for the menu.
pub fn devices_from_objects(objects: &Value) -> Vec<BluetoothDevice> {
    let mut devices = Vec::new();
    let Some(map) = objects.as_object() else {
        return devices;
    };
    let prefix = format!("{ADAPTER_PATH}/dev_");
    for (path, interfaces) in map {
        if !path.starts_with(&prefix) {
            continue;
        }
        let Some(device) = interfaces.get(DEVICE_IFACE) else {
            continue;
        };
        let alias = prop_str(device, "Alias");
        let name_value = prop_str(device, "Name");
        let address = prop_str(device, "Address");
        let name = if !alias.is_empty() {
            alias
        } else if !name_value.is_empty() {
            name_value
        } else {
            address.clone()
        };
        devices.push(BluetoothDevice {
            path: path.clone(),
            name,
            address,
            connected: prop_bool(device, "Connected"),
            paired: prop_bool(device, "Paired"),
            trusted: prop_bool(device, "Trusted"),
            icon: prop_str(device, "Icon"),
        });
    }
    sort_devices(&mut devices);
    devices
}

/// Default provider backed by BlueZ over `busctl`. Agent registration needs an
/// exported D-Bus object and is left to a host that owns one.
pub struct SystemBluetoothProvider;

fn bluetooth_status_probe() -> &'static AsyncProbe<Value> {
    static PROBE: OnceLock<AsyncProbe<Value>> = OnceLock::new();
    PROBE.get_or_init(|| {
        AsyncProbe::new("bluetooth-status-probe", || {
            let mut provider = SystemBluetoothProvider;
            let status = if provider.is_enabled() {
                BluetoothStatus {
                    enabled: true,
                    connected: provider.any_connected(),
                }
            } else {
                BluetoothStatus {
                    enabled: false,
                    connected: false,
                }
            };
            to_value(status, "bluetoothStatus").unwrap_or(Value::Null)
        })
    })
}

fn bluetooth_discovering_probe() -> &'static AsyncProbe<bool> {
    static PROBE: OnceLock<AsyncProbe<bool>> = OnceLock::new();
    PROBE.get_or_init(|| {
        AsyncProbe::new("bluetooth-discovering-probe", || {
            let mut provider = SystemBluetoothProvider;
            provider.adapter_discovering()
        })
    })
}

impl BluetoothProvider for SystemBluetoothProvider {
    fn adapter_exists(&mut self) -> bool {
        let objects = managed_objects();
        interface(&objects, ADAPTER_PATH, ADAPTER_IFACE).is_some()
    }

    fn is_enabled(&mut self) -> bool {
        busctl_json(&[
            "get-property",
            "--json=short",
            BLUEZ,
            ADAPTER_PATH,
            ADAPTER_IFACE,
            "Powered",
        ])
        .and_then(|reply| reply.get("data").and_then(Value::as_bool))
        .unwrap_or(false)
    }

    fn set_enabled(&mut self, on: bool) {
        let value = if on { "true" } else { "false" };
        let _ = run_bounded(
            "busctl",
            &[
                "set-property",
                BLUEZ,
                ADAPTER_PATH,
                ADAPTER_IFACE,
                "Powered",
                "b",
                value,
            ],
            2000,
        );
    }

    fn any_connected(&mut self) -> bool {
        let objects = managed_objects();
        let Some(map) = objects.as_object() else {
            return false;
        };
        let prefix = format!("{ADAPTER_PATH}/dev_");
        map.iter().any(|(path, interfaces)| {
            path.starts_with(&prefix)
                && interfaces
                    .get(DEVICE_IFACE)
                    .map(|device| prop_bool(device, "Connected"))
                    .unwrap_or(false)
        })
    }

    fn list_devices(&mut self) -> Vec<BluetoothDevice> {
        devices_from_objects(&managed_objects())
    }

    fn adapter_discovering(&mut self) -> bool {
        let objects = managed_objects();
        interface(&objects, ADAPTER_PATH, ADAPTER_IFACE)
            .map(|adapter| prop_bool(adapter, "Discovering"))
            .unwrap_or(false)
    }

    fn start_discovery(&mut self) -> BluetoothActionResult {
        bluez_call(ADAPTER_PATH, ADAPTER_IFACE, "StartDiscovery", &[])
    }

    fn stop_discovery(&mut self) -> BluetoothActionResult {
        bluez_call(ADAPTER_PATH, ADAPTER_IFACE, "StopDiscovery", &[])
    }

    fn connect_device(&mut self, path: &str) -> BluetoothActionResult {
        bluez_call(path, DEVICE_IFACE, "Connect", &[])
    }

    fn disconnect_device(&mut self, path: &str) -> BluetoothActionResult {
        bluez_call(path, DEVICE_IFACE, "Disconnect", &[])
    }

    fn remove_device(&mut self, path: &str) -> BluetoothActionResult {
        bluez_call(ADAPTER_PATH, ADAPTER_IFACE, "RemoveDevice", &["o", path])
    }

    fn pair_device(&mut self, path: &str) -> BluetoothActionResult {
        bluez_call(path, DEVICE_IFACE, "Pair", &[])
    }

    fn register_agent(&mut self) {}

    fn unregister_agent(&mut self) {}
}

fn bluez_call(path: &str, iface: &str, method: &str, args: &[&str]) -> BluetoothActionResult {
    let mut argv: Vec<&str> = vec!["call", BLUEZ, path, iface, method];
    argv.extend_from_slice(args);
    match run_bounded("busctl", &argv, 5000) {
        Ok(output) if output.success => BluetoothActionResult::ok(),
        Ok(output) => {
            let text = if !output.stderr.is_empty() {
                output.stderr
            } else {
                output.stdout
            };
            BluetoothActionResult::err(clean_dbus_error(&text))
        }
        Err(error) => BluetoothActionResult::err(clean_dbus_error(&error.to_string())),
    }
}

struct BluetoothState {
    provider: Box<dyn BluetoothProvider>,
    store: StateStore,
    agent_registered: bool,
}

impl BluetoothState {
    fn enabled_value(&self) -> Option<bool> {
        self.store.get(STORE_KEY).and_then(Value::as_bool)
    }

    fn status(&mut self) -> BluetoothStatus {
        if !self.provider.is_enabled() {
            return BluetoothStatus {
                enabled: false,
                connected: false,
            };
        }
        let connected = self.provider.any_connected();
        BluetoothStatus {
            enabled: true,
            connected,
        }
    }

    fn dump_store(&self) -> String {
        let value = match self.store.get(STORE_KEY) {
            Some(Value::Bool(value)) => format!("{value}"),
            Some(other) => other.to_string(),
            None => "(unset)".to_string(),
        };
        format!(
            "state.json: {}\nversion: 1\n{STORE_KEY}={value}",
            self.store.path().display()
        )
    }
}

fn default_store() -> StateStore {
    let path = match Paths::resolve(&SystemEnv) {
        Ok(paths) => paths.state_file(STORE_APP, "state.json"),
        Err(_) => PathBuf::from("state.json"),
    };
    store_at(path)
}

fn store_at(path: PathBuf) -> StateStore {
    StateStore::new(
        path,
        1,
        vec![StateKey::new(STORE_KEY, |value| value.is_boolean())],
    )
}

#[derive(Default)]
pub struct BluetoothDomain {
    inner: Option<BluetoothState>,
    events: Option<super::events::DbusWatch>,
}

#[allow(non_upper_case_globals)]
pub const BluetoothDomain: BluetoothDomain = BluetoothDomain {
    inner: None,
    events: None,
};

impl BluetoothDomain {
    pub fn with_provider(provider: Box<dyn BluetoothProvider>, store_path: PathBuf) -> Self {
        Self {
            inner: Some(BluetoothState {
                provider,
                store: store_at(store_path),
                agent_registered: false,
            }),
            events: None,
        }
    }

    fn state(&mut self) -> &mut BluetoothState {
        self.inner.get_or_insert_with(|| BluetoothState {
            provider: Box::new(SystemBluetoothProvider),
            store: default_store(),
            agent_registered: false,
        })
    }
}

fn to_value<T: Serialize>(value: T, member: &str) -> Result<Value, AppletError> {
    serde_json::to_value(value).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("bluetooth {member}: {error}"),
    })
}

fn string_arg(args: &[Value], index: usize, name: &str) -> Result<String, AppletError> {
    args.get(index)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AppletError {
            kind: AppletErrorKind::BadArg,
            message: format!("{name} must be a string"),
        })
}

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

    fn take_events(&mut self) -> Vec<super::DomainEvent> {
        if self.events.is_none() {
            self.events = super::events::spawn_dbus_watch("org.bluez", "subscribeBluetoothStatus");
        }
        let mut events = self
            .events
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default();
        let status = bluetooth_status_probe();
        if status.take_completed()
            && let Some(value) = status.cached()
        {
            events.push(DomainEvent::new("bluetoothStatus", value));
        }
        let discovering = bluetooth_discovering_probe();
        if discovering.take_completed()
            && let Some(value) = discovering.cached()
        {
            events.push(DomainEvent::new("adapterDiscovering", Value::Bool(value)));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "bluetoothEnabledStore.path" => {
                let path = self.state().store.path().to_string_lossy().to_string();
                Ok(Value::String(path))
            }
            "bluetoothEnabledStore.get" => {
                let key = string_arg(args, 0, "key")?;
                let state = self.state();
                let value = if key == STORE_KEY {
                    state
                        .enabled_value()
                        .map(Value::Bool)
                        .unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                Ok(value)
            }
            "bluetoothEnabledStore.ready" => Ok(Value::Bool(true)),
            "bluetoothEnabledStore.set" => {
                let key = string_arg(args, 0, "key")?;
                let Some(value) = args.get(1).cloned() else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "bluetoothEnabledStore.set expects key and value".to_string(),
                    });
                };
                let accepted = self.state().store.set(&key, value);
                Ok(Value::Bool(accepted))
            }
            "bluetoothEnabledStore.reload" => {
                self.state().store.reload();
                Ok(Value::Null)
            }
            "bluetoothEnabledStore.dump" => Ok(Value::String(self.state().dump_store())),
            "isBluetoothEnabled" => Ok(Value::Bool(self.state().provider.is_enabled())),
            "setBluetoothEnabled" => {
                let Some(on) = args.first().and_then(Value::as_bool) else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "setBluetoothEnabled expects a boolean".to_string(),
                    });
                };
                self.state().provider.set_enabled(on);
                Ok(Value::Null)
            }
            "bluetoothStatus" => {
                if self.inner.is_some() {
                    let status = self.state().status();
                    return to_value(status, member);
                }
                Ok(bluetooth_status_probe()
                    .get(Duration::from_millis(200))
                    .unwrap_or_else(|| {
                        to_value(
                            BluetoothStatus {
                                enabled: false,
                                connected: false,
                            },
                            member,
                        )
                        .unwrap_or(Value::Null)
                    }))
            }
            "subscribeBluetoothStatus" => Err(AppletError {
                kind: AppletErrorKind::NoSample,
                message: "bluetooth subscribeBluetoothStatus is a stream member".to_string(),
            }),
            "adapterExists" => Ok(Value::Bool(self.state().provider.adapter_exists())),
            "listBluetoothDevices" => {
                let devices = self.state().provider.list_devices();
                to_value(devices, member)
            }
            "adapterDiscovering" => {
                if self.inner.is_some() {
                    return Ok(Value::Bool(self.state().provider.adapter_discovering()));
                }
                Ok(Value::Bool(
                    bluetooth_discovering_probe()
                        .get(Duration::from_millis(200))
                        .unwrap_or(false),
                ))
            }
            "startDiscovery" => {
                let result = self.state().provider.start_discovery();
                to_value(result, member)
            }
            "stopDiscovery" => {
                let result = self.state().provider.stop_discovery();
                to_value(result, member)
            }
            "connectDevice" => {
                let path = string_arg(args, 0, "path")?;
                let result = self.state().provider.connect_device(&path);
                to_value(result, member)
            }
            "disconnectDevice" => {
                let path = string_arg(args, 0, "path")?;
                let result = self.state().provider.disconnect_device(&path);
                to_value(result, member)
            }
            "removeDevice" => {
                let path = string_arg(args, 0, "path")?;
                let result = self.state().provider.remove_device(&path);
                to_value(result, member)
            }
            "pairDevice" => {
                let path = string_arg(args, 0, "path")?;
                let result = self.state().provider.pair_device(&path);
                to_value(result, member)
            }
            "registerAgent" => {
                let state = self.state();
                if !state.agent_registered {
                    state.agent_registered = true;
                    state.provider.register_agent();
                }
                Ok(Value::Null)
            }
            "unregisterAgent" => {
                let state = self.state();
                if state.agent_registered {
                    state.agent_registered = false;
                    state.provider.unregister_agent();
                }
                Ok(Value::Null)
            }
            other => unknown("bluetooth", other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Default)]
    struct FakeBluetooth {
        enabled: bool,
        connected: bool,
        devices: Vec<BluetoothDevice>,
        discovering: bool,
        log: Vec<String>,
    }

    impl BluetoothProvider for FakeBluetooth {
        fn adapter_exists(&mut self) -> bool {
            true
        }
        fn is_enabled(&mut self) -> bool {
            self.enabled
        }
        fn set_enabled(&mut self, on: bool) {
            self.log.push(format!("enabled={on}"));
            self.enabled = on;
        }
        fn any_connected(&mut self) -> bool {
            self.connected
        }
        fn list_devices(&mut self) -> Vec<BluetoothDevice> {
            self.devices.clone()
        }
        fn adapter_discovering(&mut self) -> bool {
            self.discovering
        }
        fn start_discovery(&mut self) -> BluetoothActionResult {
            self.log.push("start".into());
            BluetoothActionResult::ok()
        }
        fn stop_discovery(&mut self) -> BluetoothActionResult {
            self.log.push("stop".into());
            BluetoothActionResult::ok()
        }
        fn connect_device(&mut self, path: &str) -> BluetoothActionResult {
            self.log.push(format!("connect={path}"));
            BluetoothActionResult::ok()
        }
        fn disconnect_device(&mut self, path: &str) -> BluetoothActionResult {
            self.log.push(format!("disconnect={path}"));
            BluetoothActionResult::ok()
        }
        fn remove_device(&mut self, path: &str) -> BluetoothActionResult {
            self.log.push(format!("remove={path}"));
            BluetoothActionResult::ok()
        }
        fn pair_device(&mut self, path: &str) -> BluetoothActionResult {
            self.log.push(format!("pair={path}"));
            BluetoothActionResult::ok()
        }
        fn register_agent(&mut self) {
            self.log.push("register".into());
        }
        fn unregister_agent(&mut self) {
            self.log.push("unregister".into());
        }
    }

    fn device(name: &str, connected: bool, paired: bool) -> BluetoothDevice {
        BluetoothDevice {
            path: format!("/org/bluez/hci0/dev_{name}"),
            name: name.to_string(),
            address: "00:11:22:33:44:55".into(),
            connected,
            paired,
            trusted: false,
            icon: "audio-card".into(),
        }
    }

    #[test]
    fn mac_only_names_cover_colon_dash_dot_and_hex_forms() {
        assert_eq!(mac_only_name("7C:4A:68:32:F0:15"), 1);
        assert_eq!(mac_only_name("7C-4A-68-32-F0-15"), 1);
        assert_eq!(mac_only_name("7C.4A.68.32.F0.15"), 1);
        assert_eq!(mac_only_name("7C4A6832F015"), 1);
        assert_eq!(mac_only_name(""), 1);
        assert_eq!(mac_only_name("   "), 1);
        assert_eq!(mac_only_name("Headphones"), 0);
        assert_eq!(mac_only_name("7C:4A:68:32:F0"), 0);
    }

    #[test]
    fn device_order_puts_named_first_then_connected_then_paired_then_name() {
        let mut devices = vec![
            device("AA:BB:CC:DD:EE:FF", true, true),
            device("Zeta", false, false),
            device("Alpha", false, false),
            device("Beta", false, true),
            device("Gamma", true, false),
            device("12345678", false, false),
        ];
        sort_devices(&mut devices);
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Gamma",
                "Beta",
                "Alpha",
                "Zeta",
                "AA:BB:CC:DD:EE:FF",
                "12345678",
            ]
        );
    }

    #[test]
    fn managed_object_parsing_reads_alias_fallback_and_flags() {
        let objects = json!({
            "/org/bluez/hci0/dev_1": {
                "org.bluez.Device1": {
                    "Alias": {"type": "s", "data": "Headphones"},
                    "Address": {"type": "s", "data": "AA:BB:CC:DD:EE:FF"},
                    "Connected": {"type": "b", "data": true},
                    "Paired": {"type": "b", "data": true},
                    "Trusted": {"type": "b", "data": false},
                    "Icon": {"type": "s", "data": "audio-headphones"}
                }
            },
            "/org/bluez/hci0/dev_2": {
                "org.bluez.Device1": {
                    "Alias": {"type": "s", "data": ""},
                    "Name": {"type": "s", "data": ""},
                    "Address": {"type": "s", "data": "11:22:33:44:55:66"}
                }
            },
            "/org/bluez/hci0": {"org.bluez.Adapter1": {}}
        });
        let devices = devices_from_objects(&objects);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "Headphones");
        assert!(devices[0].connected && devices[0].paired && !devices[0].trusted);
        assert_eq!(devices[0].icon, "audio-headphones");
        assert_eq!(devices[1].name, "11:22:33:44:55:66");
    }

    #[test]
    fn dbus_error_prefix_is_stripped() {
        assert_eq!(
            clean_dbus_error("GDBus.Error:org.bluez.Error.Failed: Not ready"),
            "Not ready"
        );
        assert_eq!(clean_dbus_error("already plain"), "already plain");
        assert_eq!(
            clean_dbus_error("Call failed: org.bluez.Error.NotReady: Resource Not Ready"),
            "Resource Not Ready"
        );
        assert_eq!(
            clean_dbus_error("org.bluez.Error.Failed: Not ready"),
            "Not ready"
        );
    }

    #[test]
    fn store_methods_round_trip_and_dump_matches_old_shape() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-devon-bt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut domain =
            BluetoothDomain::with_provider(Box::new(FakeBluetooth::default()), path.clone());
        assert_eq!(
            domain.call("bluetoothEnabledStore.path", &[]).unwrap(),
            json!(path.to_string_lossy())
        );
        assert_eq!(
            domain
                .call("bluetoothEnabledStore.get", &[json!(STORE_KEY)])
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            domain
                .call(
                    "bluetoothEnabledStore.set",
                    &[json!(STORE_KEY), json!(false)]
                )
                .unwrap(),
            json!(true)
        );
        assert_eq!(
            domain
                .call(
                    "bluetoothEnabledStore.set",
                    &[json!(STORE_KEY), json!("nope")]
                )
                .unwrap(),
            json!(false)
        );
        assert_eq!(
            domain
                .call("bluetoothEnabledStore.get", &[json!(STORE_KEY)])
                .unwrap(),
            json!(false)
        );
        let dump = domain.call("bluetoothEnabledStore.dump", &[]).unwrap();
        let expected = format!(
            "state.json: {}\nversion: 1\nbluetoothEnabled=false",
            path.display()
        );
        assert_eq!(dump, Value::String(expected));
        assert_eq!(
            domain
                .call("bluetoothEnabledStore.ready", &[json!(STORE_KEY)])
                .unwrap(),
            json!(true)
        );
        assert_eq!(
            domain.call("bluetoothEnabledStore.reload", &[]).unwrap(),
            Value::Null
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn domain_members_dispatch_actions_and_validate_args() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-devon-bt2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut domain = BluetoothDomain::with_provider(Box::new(FakeBluetooth::default()), path);
        assert_eq!(
            domain.call("bluetoothStatus", &[]).unwrap(),
            json!({"enabled": false, "connected": false})
        );
        domain.call("setBluetoothEnabled", &[json!(true)]).unwrap();
        assert_eq!(domain.call("isBluetoothEnabled", &[]).unwrap(), json!(true));
        assert_eq!(
            domain.call("startDiscovery", &[]).unwrap(),
            json!({"ok": true})
        );
        assert_eq!(
            domain
                .call("connectDevice", &[json!("/org/bluez/hci0/dev_1")])
                .unwrap(),
            json!({"ok": true})
        );
        assert_eq!(
            domain.call("connectDevice", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain
                .call("setBluetoothEnabled", &[json!("x")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(domain.call("registerAgent", &[]).unwrap(), Value::Null);
        assert_eq!(domain.call("unregisterAgent", &[]).unwrap(), Value::Null);
        assert_eq!(
            domain
                .call("subscribeBluetoothStatus", &[])
                .unwrap_err()
                .kind,
            AppletErrorKind::NoSample
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
