use super::*;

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

pub(super) fn rank(device: &BluetoothDevice) -> u8 {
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
    fn set_enabled(&mut self, on: bool) -> BluetoothActionResult;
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

pub(super) fn busctl_json(args: &[&str]) -> Option<Value> {
    let output = run_bounded("busctl", args, 2000).ok()?;
    if !output.success {
        return None;
    }
    serde_json::from_str(&output.stdout).ok()
}

pub(super) fn managed_objects() -> Value {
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

pub(super) fn interface<'a>(objects: &'a Value, path: &str, iface: &str) -> Option<&'a Value> {
    objects.get(path)?.get(iface)
}

pub(super) fn prop_value<'a>(iface: &'a Value, key: &str) -> Option<&'a Value> {
    iface.get(key)?.get("data")
}

pub(super) fn prop_str(iface: &Value, key: &str) -> String {
    prop_value(iface, key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub(super) fn prop_bool(iface: &Value, key: &str) -> bool {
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

    fn set_enabled(&mut self, on: bool) -> BluetoothActionResult {
        let value = if on { "true" } else { "false" };
        busctl_action(run_bounded(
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
        ))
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

pub(super) fn busctl_action(
    result: std::io::Result<crate::domains::fs::CommandOutput>,
) -> BluetoothActionResult {
    match result {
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

pub(super) fn bluez_call(
    path: &str,
    iface: &str,
    method: &str,
    args: &[&str],
) -> BluetoothActionResult {
    let mut argv: Vec<&str> = vec!["call", BLUEZ, path, iface, method];
    argv.extend_from_slice(args);
    busctl_action(run_bounded("busctl", &argv, 5000))
}

pub(super) struct BluetoothState {
    pub(super) provider: Box<dyn BluetoothProvider>,
    pub(super) store: StateStore,
    pub(super) agent_registered: bool,
}

impl BluetoothState {
    pub(super) fn status(&mut self) -> BluetoothStatus {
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
}

pub(super) fn dump_store(store: &StateStore) -> String {
    let value = match store.get(STORE_KEY) {
        Some(Value::Bool(value)) => format!("{value}"),
        Some(other) => other.to_string(),
        None => "(unset)".to_string(),
    };
    format!(
        "state.json: {}\nversion: 1\n{STORE_KEY}={value}",
        store.path().display()
    )
}

pub(super) fn default_store() -> StateStore {
    let path = match Paths::resolve(&SystemEnv) {
        Ok(paths) => paths.state_file(STORE_APP, "state.json"),
        Err(_) => PathBuf::from("state.json"),
    };
    store_at(path)
}

pub(super) fn store_at(path: PathBuf) -> StateStore {
    StateStore::new(
        path,
        1,
        vec![StateKey::new(STORE_KEY, |value| value.is_boolean())],
    )
}
