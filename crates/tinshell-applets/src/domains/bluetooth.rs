//! Bluetooth applet backend domain.
//!
//! BlueZ does not remember adapter power across reboots, so the user's choice
//! is persisted in the `bluetooth` state store and re-applied when the applet
//! starts. Device enumeration lists the same rows in the same menu order.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_paths::{Paths, SystemEnv};
use tinshell_services::dbus::{
    DbusValue, HEADER_DESTINATION, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER,
    Message, SessionBus, TYPE_METHOD_CALL,
};
use tinshell_state::{StateKey, StateStore};

use super::fs::run_bounded;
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

fn busctl_action(result: std::io::Result<super::fs::CommandOutput>) -> BluetoothActionResult {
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

fn bluez_call(path: &str, iface: &str, method: &str, args: &[&str]) -> BluetoothActionResult {
    let mut argv: Vec<&str> = vec!["call", BLUEZ, path, iface, method];
    argv.extend_from_slice(args);
    busctl_action(run_bounded("busctl", &argv, 5000))
}

/// One incoming BlueZ agent method call.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentCall {
    pub member: String,
    pub values: Vec<DbusValue>,
}

/// Transport behind the BlueZ Agent1 object.
pub trait AgentLink: Send {
    fn call(
        &mut self,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Vec<DbusValue>, String>;
    fn read_call(&mut self, timeout: Duration) -> Result<Option<AgentCall>, String>;
    fn reply(
        &mut self,
        call: &AgentCall,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), String>;
}

/// Reply for one Agent1 method under the NoInputNoOutput capability.
pub fn agent_reply(member: &str) -> Result<(&'static str, Vec<DbusValue>), String> {
    match member {
        "RequestPinCode" => Ok(("s", vec![DbusValue::String("0000".to_string())])),
        "RequestPasskey" => Ok(("u", vec![DbusValue::UInt32(0)])),
        "Release"
        | "Cancel"
        | "DisplayPinCode"
        | "DisplayPasskey"
        | "RequestConfirmation"
        | "RequestAuthorization"
        | "AuthorizeService" => Ok(("", Vec::new())),
        other => Err(format!("unknown agent method {other}")),
    }
}

struct AgentCallEnvelope {
    reply_serial: u32,
    sender: String,
}

/// System-bus link variant retaining call metadata for method returns.
pub struct SystemAgentBus {
    bus: SessionBus,
    pending: Option<AgentCallEnvelope>,
}

impl SystemAgentBus {
    pub fn connect() -> Result<Self, String> {
        let bus = SessionBus::connect_system().map_err(|error| error.to_string())?;
        Ok(Self { bus, pending: None })
    }
}

impl AgentLink for SystemAgentBus {
    fn call(
        &mut self,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Vec<DbusValue>, String> {
        let serial = self.bus.allocate_serial();
        let message = Message::method_call(
            serial,
            BLUEZ,
            BLUEZ_ROOT,
            AGENT_MANAGER,
            member,
            signature,
            values,
        )
        .map_err(|error| error.to_string())?;
        self.bus.set_read_timeout(Duration::from_millis(500));
        let reply = self.bus.call(&message).map_err(|error| error.to_string())?;
        reply.body_values().map_err(|error| error.to_string())
    }

    fn read_call(&mut self, timeout: Duration) -> Result<Option<AgentCall>, String> {
        self.bus.set_read_timeout(timeout);
        let Some(message) = self.bus.read_message().map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        if message.msg_type != TYPE_METHOD_CALL {
            return Ok(None);
        }
        let path = message.header_string(HEADER_PATH).unwrap_or("");
        let interface = message.header_string(HEADER_INTERFACE).unwrap_or("");
        if path != AGENT_PATH || interface != "org.bluez.Agent1" {
            return Ok(None);
        }
        let member = message
            .header_string(HEADER_MEMBER)
            .unwrap_or("")
            .to_string();
        let values = message.body_values().map_err(|error| error.to_string())?;
        let sender = message
            .header_string(HEADER_SENDER)
            .unwrap_or("")
            .to_string();
        self.pending = Some(AgentCallEnvelope {
            reply_serial: message.serial,
            sender,
        });
        Ok(Some(AgentCall { member, values }))
    }

    fn reply(
        &mut self,
        call: &AgentCall,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), String> {
        let Some(envelope) = self.pending.take() else {
            return Ok(());
        };
        let _ = call;
        let serial = self.bus.allocate_serial();
        let mut message = Message::method_return(serial, envelope.reply_serial, signature, values)
            .map_err(|error| error.to_string())?;
        if !envelope.sender.is_empty() {
            message = message.set_header(
                HEADER_DESTINATION,
                DbusValue::String(envelope.sender.clone()),
            );
        }
        self.bus
            .write_message(&message)
            .map_err(|error| error.to_string())
    }
}

enum AgentCommand {
    Register,
    Unregister,
    Shutdown,
}

/// Background worker serving BlueZ AgentManager registration and callbacks.
pub struct BlueZAgent {
    sender: Sender<AgentCommand>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl BlueZAgent {
    pub fn spawn(link: Box<dyn AgentLink>) -> Self {
        Self::spawn_lazy(move || Ok(link))
    }

    pub fn spawn_system() -> Self {
        Self::spawn_lazy(|| {
            SystemAgentBus::connect().map(|bus| Box::new(bus) as Box<dyn AgentLink>)
        })
    }

    fn spawn_lazy(
        build: impl FnOnce() -> Result<Box<dyn AgentLink>, String> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = channel();
        let join = std::thread::Builder::new()
            .name("tinshell-bluez-agent".to_string())
            .spawn(move || {
                let mut builder = Some(build);
                let mut link: Option<Box<dyn AgentLink>> = None;
                loop {
                    // Without a bus link no callbacks can arrive, so block on
                    // commands instead of waking every 25 ms to poll nothing.
                    let command = if link.is_some() {
                        match receiver.try_recv() {
                            Ok(command) => Some(command),
                            Err(std::sync::mpsc::TryRecvError::Empty) => None,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                Some(AgentCommand::Shutdown)
                            }
                        }
                    } else {
                        match receiver.recv() {
                            Ok(command) => Some(command),
                            Err(_) => Some(AgentCommand::Shutdown),
                        }
                    };
                    match command {
                        Some(AgentCommand::Register) => {
                            if link.is_none()
                                && let Some(build) = builder.take()
                            {
                                link = build().ok();
                            }
                            if let Some(link) = link.as_mut() {
                                let _ = link.call(
                                    "RegisterAgent",
                                    "os",
                                    &[
                                        DbusValue::ObjectPath(AGENT_PATH.to_string()),
                                        DbusValue::String(AGENT_CAPABILITY.to_string()),
                                    ],
                                );
                                let _ = link.call(
                                    "RequestDefaultAgent",
                                    "o",
                                    &[DbusValue::ObjectPath(AGENT_PATH.to_string())],
                                );
                            }
                        }
                        Some(AgentCommand::Unregister) => {
                            if let Some(link) = link.as_mut() {
                                let _ = link.call(
                                    "UnregisterAgent",
                                    "o",
                                    &[DbusValue::ObjectPath(AGENT_PATH.to_string())],
                                );
                            }
                        }
                        Some(AgentCommand::Shutdown) => break,
                        None => {}
                    }
                    if let Some(link) = link.as_mut() {
                        match link.read_call(Duration::from_millis(100)) {
                            Ok(Some(call)) => {
                                if let Ok((signature, values)) = agent_reply(&call.member) {
                                    let _ = link.reply(&call, signature, &values);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => std::thread::sleep(Duration::from_millis(50)),
                        }
                    }
                }
            })
            .ok();
        Self { sender, join }
    }

    pub fn register(&self) {
        let _ = self.sender.send(AgentCommand::Register);
    }

    pub fn unregister(&self) {
        let _ = self.sender.send(AgentCommand::Unregister);
    }
}

impl Drop for BlueZAgent {
    fn drop(&mut self) {
        let _ = self.sender.send(AgentCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct BluetoothState {
    provider: Box<dyn BluetoothProvider>,
    store: StateStore,
    agent_registered: bool,
}

impl BluetoothState {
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
}

fn dump_store(store: &StateStore) -> String {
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

enum BtJob {
    Status,
    List,
    Discovering,
    AdapterExists,
    SetEnabled(bool),
    StartDiscovery,
    StopDiscovery,
    Connect(String),
    Disconnect(String),
    Remove(String),
    Pair(String),
}

enum BtDone {
    Status(BluetoothStatus),
    Devices(Vec<BluetoothDevice>),
    Discovering(bool),
    AdapterExists(bool),
    Action(BluetoothActionResult),
    SetEnabled {
        enabled: bool,
        result: BluetoothActionResult,
    },
}

struct BtJobResult {
    op: &'static str,
    done: BtDone,
}

struct BackgroundBluetooth {
    sender: Sender<BtJob>,
    receiver: Receiver<BtJobResult>,
    pending: BTreeSet<&'static str>,
    status: BluetoothStatus,
    devices: Vec<BluetoothDevice>,
    discovering: bool,
    adapter_exists: bool,
    store: StateStore,
    agent: Option<BlueZAgent>,
    agent_registered: bool,
    wake: Option<super::events::WakeFlag>,
}

fn agent_live() -> bool {
    !cfg!(test) && std::env::var("TINSHELL_DEV").ok().as_deref() != Some("1")
}

impl BackgroundBluetooth {
    fn new(
        provider: Box<dyn BluetoothProvider>,
        store: StateStore,
        wake: Option<super::events::WakeFlag>,
    ) -> Self {
        let (job_tx, job_rx) = channel::<BtJob>();
        let (done_tx, done_rx) = channel::<BtJobResult>();
        let worker_wake = wake.clone();
        let mut provider = provider;
        std::thread::Builder::new()
            .name("tinshell-bluetooth-worker".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let (op, done) = match job {
                        BtJob::Status => {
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
                            ("status", BtDone::Status(status))
                        }
                        BtJob::List => ("list", BtDone::Devices(provider.list_devices())),
                        BtJob::Discovering => (
                            "discovering",
                            BtDone::Discovering(provider.adapter_discovering()),
                        ),
                        BtJob::AdapterExists => (
                            "adapterExists",
                            BtDone::AdapterExists(provider.adapter_exists()),
                        ),
                        BtJob::SetEnabled(on) => {
                            let result = provider.set_enabled(on);
                            (
                                "setEnabled",
                                BtDone::SetEnabled {
                                    enabled: on,
                                    result,
                                },
                            )
                        }
                        BtJob::StartDiscovery => {
                            ("startDiscovery", BtDone::Action(provider.start_discovery()))
                        }
                        BtJob::StopDiscovery => {
                            ("stopDiscovery", BtDone::Action(provider.stop_discovery()))
                        }
                        BtJob::Connect(path) => (
                            "connectDevice",
                            BtDone::Action(provider.connect_device(&path)),
                        ),
                        BtJob::Disconnect(path) => (
                            "disconnectDevice",
                            BtDone::Action(provider.disconnect_device(&path)),
                        ),
                        BtJob::Remove(path) => (
                            "removeDevice",
                            BtDone::Action(provider.remove_device(&path)),
                        ),
                        BtJob::Pair(path) => {
                            ("pairDevice", BtDone::Action(provider.pair_device(&path)))
                        }
                    };
                    if done_tx.send(BtJobResult { op, done }).is_err() {
                        break;
                    }
                    if let Some(wake) = &worker_wake {
                        wake.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            })
            .ok();
        Self {
            sender: job_tx,
            receiver: done_rx,
            pending: BTreeSet::new(),
            status: BluetoothStatus {
                enabled: false,
                connected: false,
            },
            devices: Vec::new(),
            discovering: false,
            adapter_exists: true,
            store,
            agent: None,
            agent_registered: false,
            wake,
        }
    }

    fn queue(&mut self, op: &'static str, job: BtJob) {
        if op == "setEnabled" || self.pending.insert(op) {
            let _ = self.sender.send(job);
        }
    }

    fn refresh(&mut self) {
        self.queue("status", BtJob::Status);
        self.queue("discovering", BtJob::Discovering);
        self.queue("list", BtJob::List);
    }

    fn ensure_agent(&mut self) -> Option<&BlueZAgent> {
        if self.agent.is_none() && agent_live() {
            self.agent = Some(BlueZAgent::spawn_system());
        }
        self.agent.as_ref()
    }
}

enum BluetoothInner {
    Inline(BluetoothState),
    Background(BackgroundBluetooth),
}

#[derive(Default)]
pub struct BluetoothDomain {
    inner: Option<BluetoothInner>,
    events: Option<super::events::DbusWatch>,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const BluetoothDomain: BluetoothDomain = BluetoothDomain {
    inner: None,
    events: None,
    wake: None,
};

impl BluetoothDomain {
    pub fn with_provider(provider: Box<dyn BluetoothProvider>, store_path: PathBuf) -> Self {
        Self {
            inner: Some(BluetoothInner::Inline(BluetoothState {
                provider,
                store: store_at(store_path),
                agent_registered: false,
            })),
            events: None,
            wake: None,
        }
    }

    /// Build a domain whose provider calls run on a background worker.
    pub fn with_background_provider(
        provider: Box<dyn BluetoothProvider>,
        store_path: PathBuf,
    ) -> Self {
        Self {
            inner: Some(BluetoothInner::Background(BackgroundBluetooth::new(
                provider,
                store_at(store_path),
                None,
            ))),
            events: None,
            wake: None,
        }
    }

    fn inline(&mut self) -> Option<&mut BluetoothState> {
        match &mut self.inner {
            Some(BluetoothInner::Inline(state)) => Some(state),
            _ => None,
        }
    }

    fn background(&mut self) -> &mut BackgroundBluetooth {
        let wake = self.wake.clone();
        if !matches!(self.inner, Some(BluetoothInner::Background(_))) {
            let (provider, store): (Box<dyn BluetoothProvider>, StateStore) =
                match self.inner.take() {
                    Some(BluetoothInner::Inline(state)) => (state.provider, state.store),
                    _ => (Box::new(SystemBluetoothProvider), default_store()),
                };
            self.inner = Some(BluetoothInner::Background(BackgroundBluetooth::new(
                provider,
                store,
                wake.clone(),
            )));
        }
        if let Some(BluetoothInner::Background(background)) = &mut self.inner {
            background.wake = wake;
        }
        match self.inner.as_mut() {
            Some(BluetoothInner::Background(background)) => background,
            _ => unreachable!("background state was just installed"),
        }
    }

    fn store_mut(&mut self) -> &mut StateStore {
        if self.inline().is_some() {
            return &mut self.inline().unwrap().store;
        }
        &mut self.background().store
    }

    fn dump_store(&mut self) -> String {
        if self.inline().is_some() {
            return dump_store(&self.inline().unwrap().store);
        }
        dump_store(&self.background().store)
    }
}

fn to_value<T: Serialize>(value: T, member: &str) -> Result<Value, AppletError> {
    serde_json::to_value(value).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("bluetooth {member}: {error}"),
    })
}

fn action_result_value(
    result: BluetoothActionResult,
    action: &str,
    enabled: Option<bool>,
) -> Value {
    let mut value =
        to_value(result, "bluetoothActionResult").unwrap_or_else(|_| json!({"ok": false}));
    if let Some(object) = value.as_object_mut() {
        object.insert("action".to_string(), Value::String(action.to_string()));
        if let Some(enabled) = enabled {
            object.insert("enabled".to_string(), Value::Bool(enabled));
        }
    }
    value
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

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake.clone());
        if let Some(BluetoothInner::Background(background)) = &mut self.inner {
            background.wake = Some(wake);
        }
    }

    fn needs_poll(&self) -> bool {
        false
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
            self.events = super::events::spawn_dbus_watch(
                "org.bluez",
                "subscribeBluetoothStatus",
                self.wake.clone(),
            );
        }
        let mut events = self
            .events
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default();
        if !events.is_empty()
            && let Some(BluetoothInner::Background(background)) = &mut self.inner
        {
            background.refresh();
        }
        let mut done = Vec::new();
        if let Some(BluetoothInner::Background(background)) = &mut self.inner {
            while let Ok(result) = background.receiver.try_recv() {
                done.push(result);
            }
        }
        for result in done {
            let Some(BluetoothInner::Background(background)) = &mut self.inner else {
                break;
            };
            let op = result.op;
            background.pending.remove(op);
            match result.done {
                BtDone::Status(status) => {
                    background.status = status.clone();
                    events.push(DomainEvent::new(
                        "bluetoothStatus",
                        to_value(status, "bluetoothStatus").unwrap_or(Value::Null),
                    ));
                }
                BtDone::Devices(devices) => {
                    background.devices = devices.clone();
                    events.push(DomainEvent::new(
                        "listBluetoothDevices",
                        to_value(devices, "listBluetoothDevices").unwrap_or(Value::Null),
                    ));
                }
                BtDone::Discovering(discovering) => {
                    background.discovering = discovering;
                    events.push(DomainEvent::new(
                        "adapterDiscovering",
                        Value::Bool(discovering),
                    ));
                }
                BtDone::AdapterExists(exists) => {
                    background.adapter_exists = exists;
                    events.push(DomainEvent::new("adapterExists", Value::Bool(exists)));
                }
                BtDone::Action(result) => {
                    events.push(DomainEvent::new(
                        "bluetoothActionResult",
                        action_result_value(result, op, None),
                    ));
                    background.refresh();
                }
                BtDone::SetEnabled { enabled, result } => {
                    events.push(DomainEvent::new(
                        "bluetoothActionResult",
                        action_result_value(result, "setEnabled", Some(enabled)),
                    ));
                    background.queue("adapterExists", BtJob::AdapterExists);
                    background.refresh();
                }
            }
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "bluetoothEnabledStore.path" => {
                let path = if let Some(state) = self.inline() {
                    state.store.path().to_string_lossy().to_string()
                } else {
                    self.background().store.path().to_string_lossy().to_string()
                };
                Ok(Value::String(path))
            }
            "bluetoothEnabledStore.get" => {
                let key = string_arg(args, 0, "key")?;
                let value = if key == STORE_KEY {
                    self.store_mut()
                        .get(STORE_KEY)
                        .filter(|value| value.is_boolean())
                        .cloned()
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
                let accepted = self.store_mut().set(&key, value);
                Ok(Value::Bool(accepted))
            }
            "bluetoothEnabledStore.reload" => {
                self.store_mut().reload();
                Ok(Value::Null)
            }
            "bluetoothEnabledStore.dump" => Ok(Value::String(self.dump_store())),
            "isBluetoothEnabled" => {
                if let Some(state) = self.inline() {
                    return Ok(Value::Bool(state.provider.is_enabled()));
                }
                let background = self.background();
                background.queue("status", BtJob::Status);
                Ok(Value::Bool(background.status.enabled))
            }
            "setBluetoothEnabled" => {
                let Some(on) = args.first().and_then(Value::as_bool) else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "setBluetoothEnabled expects a boolean".to_string(),
                    });
                };
                if let Some(state) = self.inline() {
                    let result = state.provider.set_enabled(on);
                    return Ok(action_result_value(result, "setEnabled", Some(on)));
                }
                self.background().queue("setEnabled", BtJob::SetEnabled(on));
                Ok(json!({"ok": true, "pending": true, "action": "setEnabled", "enabled": on}))
            }
            "bluetoothStatus" => {
                if let Some(state) = self.inline() {
                    let status = state.status();
                    return to_value(status, member);
                }
                let background = self.background();
                background.queue("status", BtJob::Status);
                Ok(to_value(background.status.clone(), member).unwrap_or(Value::Null))
            }
            "subscribeBluetoothStatus" => Err(AppletError {
                kind: AppletErrorKind::NoSample,
                message: "bluetooth subscribeBluetoothStatus is a stream member".to_string(),
            }),
            "adapterExists" => {
                if let Some(state) = self.inline() {
                    return Ok(Value::Bool(state.provider.adapter_exists()));
                }
                let background = self.background();
                background.queue("adapterExists", BtJob::AdapterExists);
                Ok(Value::Bool(background.adapter_exists))
            }
            "listBluetoothDevices" => {
                if let Some(state) = self.inline() {
                    let devices = state.provider.list_devices();
                    return to_value(devices, member);
                }
                let background = self.background();
                background.queue("list", BtJob::List);
                to_value(background.devices.clone(), member)
            }
            "adapterDiscovering" => {
                if let Some(state) = self.inline() {
                    return Ok(Value::Bool(state.provider.adapter_discovering()));
                }
                let background = self.background();
                background.queue("discovering", BtJob::Discovering);
                Ok(Value::Bool(background.discovering))
            }
            "startDiscovery" => {
                if let Some(state) = self.inline() {
                    let result = state.provider.start_discovery();
                    return to_value(result, member);
                }
                self.background()
                    .queue("startDiscovery", BtJob::StartDiscovery);
                Ok(json!({"ok": true, "pending": true, "action": member}))
            }
            "stopDiscovery" => {
                if let Some(state) = self.inline() {
                    let result = state.provider.stop_discovery();
                    return to_value(result, member);
                }
                self.background()
                    .queue("stopDiscovery", BtJob::StopDiscovery);
                Ok(json!({"ok": true, "pending": true, "action": member}))
            }
            "connectDevice" => {
                let path = string_arg(args, 0, "path")?;
                if let Some(state) = self.inline() {
                    let result = state.provider.connect_device(&path);
                    return to_value(result, member);
                }
                self.background()
                    .queue("connectDevice", BtJob::Connect(path));
                Ok(json!({"ok": true, "pending": true, "action": member}))
            }
            "disconnectDevice" => {
                let path = string_arg(args, 0, "path")?;
                if let Some(state) = self.inline() {
                    let result = state.provider.disconnect_device(&path);
                    return to_value(result, member);
                }
                self.background()
                    .queue("disconnectDevice", BtJob::Disconnect(path));
                Ok(json!({"ok": true, "pending": true, "action": member}))
            }
            "removeDevice" => {
                let path = string_arg(args, 0, "path")?;
                if let Some(state) = self.inline() {
                    let result = state.provider.remove_device(&path);
                    return to_value(result, member);
                }
                self.background().queue("removeDevice", BtJob::Remove(path));
                Ok(json!({"ok": true, "pending": true, "action": member}))
            }
            "pairDevice" => {
                let path = string_arg(args, 0, "path")?;
                if let Some(state) = self.inline() {
                    let result = state.provider.pair_device(&path);
                    return to_value(result, member);
                }
                self.background().queue("pairDevice", BtJob::Pair(path));
                Ok(json!({"ok": true, "pending": true, "action": member}))
            }
            "registerAgent" => {
                if let Some(state) = self.inline() {
                    if !state.agent_registered {
                        state.agent_registered = true;
                        state.provider.register_agent();
                    }
                    return Ok(Value::Null);
                }
                let background = self.background();
                if !background.agent_registered {
                    background.agent_registered = true;
                    if let Some(agent) = background.ensure_agent() {
                        agent.register();
                    }
                }
                Ok(Value::Null)
            }
            "unregisterAgent" => {
                if let Some(state) = self.inline() {
                    if state.agent_registered {
                        state.agent_registered = false;
                        state.provider.unregister_agent();
                    }
                    return Ok(Value::Null);
                }
                let background = self.background();
                if background.agent_registered {
                    background.agent_registered = false;
                    if let Some(agent) = background.agent.as_ref() {
                        agent.unregister();
                    }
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
        toggle_error: Option<String>,
        log: Vec<String>,
    }

    impl BluetoothProvider for FakeBluetooth {
        fn adapter_exists(&mut self) -> bool {
            true
        }
        fn is_enabled(&mut self) -> bool {
            self.enabled
        }
        fn set_enabled(&mut self, on: bool) -> BluetoothActionResult {
            self.log.push(format!("enabled={on}"));
            if let Some(error) = &self.toggle_error {
                return BluetoothActionResult::err(error.clone());
            }
            self.enabled = on;
            BluetoothActionResult::ok()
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
    type AgentReplies = std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<DbusValue>)>>>;

    struct FakeAgentLink {
        calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        incoming: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<AgentCall>>>,
        replies: AgentReplies,
    }

    impl AgentLink for FakeAgentLink {
        fn call(
            &mut self,
            member: &str,
            _signature: &str,
            _values: &[DbusValue],
        ) -> Result<Vec<DbusValue>, String> {
            self.calls.lock().unwrap().push(member.to_string());
            Ok(Vec::new())
        }
        fn read_call(&mut self, _timeout: Duration) -> Result<Option<AgentCall>, String> {
            let next = self.incoming.lock().unwrap().pop_front();
            if next.is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(next)
        }
        fn reply(
            &mut self,
            call: &AgentCall,
            signature: &str,
            values: &[DbusValue],
        ) -> Result<(), String> {
            let _ = call;
            self.replies
                .lock()
                .unwrap()
                .push((signature.to_string(), values.to_vec()));
            Ok(())
        }
    }

    fn wait_until(mut ready: impl FnMut() -> bool, label: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !ready() {
            assert!(std::time::Instant::now() < deadline, "timed out: {label}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn agent_worker_registers_default_agent_and_answers_callbacks() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let incoming =
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let replies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let agent = BlueZAgent::spawn(Box::new(FakeAgentLink {
            calls: std::sync::Arc::clone(&calls),
            incoming: std::sync::Arc::clone(&incoming),
            replies: std::sync::Arc::clone(&replies),
        }));
        agent.register();
        wait_until(
            || {
                let calls = calls.lock().unwrap();
                calls.iter().any(|call| call == "RegisterAgent")
                    && calls.iter().any(|call| call == "RequestDefaultAgent")
            },
            "register calls",
        );
        incoming.lock().unwrap().push_back(AgentCall {
            member: "RequestConfirmation".to_string(),
            values: vec![],
        });
        wait_until(|| replies.lock().unwrap().len() == 1, "confirmation reply");
        assert_eq!(replies.lock().unwrap()[0], (String::new(), Vec::new()));
        incoming.lock().unwrap().push_back(AgentCall {
            member: "RequestPinCode".to_string(),
            values: vec![],
        });
        wait_until(|| replies.lock().unwrap().len() == 2, "pin reply");
        assert_eq!(
            replies.lock().unwrap()[1],
            ("s".to_string(), vec![DbusValue::String("0000".to_string())])
        );
        incoming.lock().unwrap().push_back(AgentCall {
            member: "RequestPasskey".to_string(),
            values: vec![],
        });
        wait_until(|| replies.lock().unwrap().len() == 3, "passkey reply");
        assert_eq!(
            replies.lock().unwrap()[2],
            ("u".to_string(), vec![DbusValue::UInt32(0)])
        );
        assert_eq!(agent_reply("Release").unwrap(), ("", Vec::new()));
        assert!(agent_reply("Bogus").is_err());
        agent.unregister();
        wait_until(
            || {
                calls
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|call| call == "UnregisterAgent")
            },
            "unregister call",
        );
    }

    struct BlockingBluetooth {
        status: std::sync::Arc<std::sync::Mutex<BluetoothStatus>>,
        devices: Vec<BluetoothDevice>,
        list_started: std::sync::mpsc::Sender<()>,
        list_release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl BluetoothProvider for BlockingBluetooth {
        fn adapter_exists(&mut self) -> bool {
            true
        }
        fn is_enabled(&mut self) -> bool {
            self.status.lock().unwrap().enabled
        }
        fn set_enabled(&mut self, _on: bool) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn any_connected(&mut self) -> bool {
            self.status.lock().unwrap().connected
        }
        fn list_devices(&mut self) -> Vec<BluetoothDevice> {
            let _ = self.list_started.send(());
            let _ = self
                .list_release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2));
            self.devices.clone()
        }
        fn adapter_discovering(&mut self) -> bool {
            false
        }
        fn start_discovery(&mut self) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn stop_discovery(&mut self) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn connect_device(&mut self, _path: &str) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn disconnect_device(&mut self, _path: &str) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn remove_device(&mut self, _path: &str) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn pair_device(&mut self, _path: &str) -> BluetoothActionResult {
            BluetoothActionResult::ok()
        }
        fn register_agent(&mut self) {}
        fn unregister_agent(&mut self) {}
    }

    fn test_store_path(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-bt-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("state.json")
    }

    #[test]
    fn blocking_provider_work_runs_off_caller_path_and_emits_events() {
        use std::time::{Duration, Instant};
        let path = test_store_path("bg");
        let store_dir = path.parent().unwrap().to_path_buf();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut domain = BluetoothDomain::with_background_provider(
            Box::new(BlockingBluetooth {
                status: std::sync::Arc::new(std::sync::Mutex::new(BluetoothStatus {
                    enabled: true,
                    connected: false,
                })),
                devices: vec![device("Headphones", true, true)],
                list_started: started_tx,
                list_release: std::sync::Mutex::new(release_rx),
            }),
            path,
        );
        let began = Instant::now();
        assert_eq!(domain.call("listBluetoothDevices", &[]).unwrap(), json!([]));
        assert!(
            began.elapsed() < Duration::from_millis(150),
            "listBluetoothDevices blocked caller for {:?}",
            began.elapsed()
        );
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("list worker started");
        let began = Instant::now();
        let connect = domain
            .call("connectDevice", &[json!("/org/bluez/hci0/dev_Headphones")])
            .unwrap();
        assert_eq!(connect["pending"], true);
        assert!(began.elapsed() < Duration::from_millis(150));
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while !events
            .iter()
            .any(|event: &DomainEvent| event.member == "bluetoothActionResult")
            && Instant::now() < deadline
        {
            events.extend(domain.take_events());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            events.iter().any(|event| {
                event.member == "listBluetoothDevices"
                    && event.value[0]["name"] == "Headphones"
                    && event.value[0]["connected"] == true
            }),
            "device list event missing: {events:?}"
        );
        assert!(
            events.iter().any(|event| {
                event.member == "bluetoothActionResult"
                    && event.value["action"] == "connectDevice"
                    && event.value["ok"] == true
            }),
            "action result event missing: {events:?}"
        );
        let _ = std::fs::remove_dir_all(&store_dir);
    }

    #[test]
    fn background_toggle_actions_allow_repeats_and_report_enabled_state() {
        use std::time::{Duration, Instant};
        let path = test_store_path("toggle-repeat");
        let store_dir = path.parent().unwrap().to_path_buf();
        let mut domain =
            BluetoothDomain::with_background_provider(Box::new(FakeBluetooth::default()), path);
        assert_eq!(
            domain.call("setBluetoothEnabled", &[json!(true)]).unwrap()["pending"],
            json!(true)
        );
        assert_eq!(
            domain.call("setBluetoothEnabled", &[json!(false)]).unwrap()["pending"],
            json!(true)
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut results: Vec<(bool, bool)> = Vec::new();
        while results.len() < 2 && Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "bluetoothActionResult" && event.value["action"] == "setEnabled"
                {
                    results.push((
                        event.value["ok"].as_bool().unwrap_or(false),
                        event.value["enabled"].as_bool().unwrap_or(false),
                    ));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(results, vec![(true, true), (true, false)]);

        let fail_path = test_store_path("toggle-fail");
        let fail_dir = fail_path.parent().unwrap().to_path_buf();
        let mut failing = BluetoothDomain::with_background_provider(
            Box::new(FakeBluetooth {
                toggle_error: Some("adapter busy".to_string()),
                ..FakeBluetooth::default()
            }),
            fail_path,
        );
        failing.call("setBluetoothEnabled", &[json!(true)]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut failure: Option<Value> = None;
        while failure.is_none() && Instant::now() < deadline {
            for event in failing.take_events() {
                if event.member == "bluetoothActionResult" && event.value["action"] == "setEnabled"
                {
                    failure = Some(event.value);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let failure = failure.expect("setEnabled failure result");
        assert_eq!(failure["ok"], json!(false));
        assert_eq!(failure["enabled"], json!(true));
        assert_eq!(failure["error"], json!("adapter busy"));
        let _ = std::fs::remove_dir_all(&store_dir);
        let _ = std::fs::remove_dir_all(&fail_dir);
    }

    #[test]
    fn scripted_bluez_signal_refreshes_background_status() {
        use std::sync::Arc;
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        let path = test_store_path("signal");
        let store_dir = path.parent().unwrap().to_path_buf();
        let status = Arc::new(Mutex::new(BluetoothStatus {
            enabled: true,
            connected: false,
        }));
        struct StaticBluetooth(Arc<Mutex<BluetoothStatus>>);
        impl BluetoothProvider for StaticBluetooth {
            fn adapter_exists(&mut self) -> bool {
                true
            }
            fn is_enabled(&mut self) -> bool {
                self.0.lock().unwrap().enabled
            }
            fn set_enabled(&mut self, _on: bool) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn any_connected(&mut self) -> bool {
                self.0.lock().unwrap().connected
            }
            fn list_devices(&mut self) -> Vec<BluetoothDevice> {
                Vec::new()
            }
            fn adapter_discovering(&mut self) -> bool {
                false
            }
            fn start_discovery(&mut self) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn stop_discovery(&mut self) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn connect_device(&mut self, _path: &str) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn disconnect_device(&mut self, _path: &str) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn remove_device(&mut self, _path: &str) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn pair_device(&mut self, _path: &str) -> BluetoothActionResult {
                BluetoothActionResult::ok()
            }
            fn register_agent(&mut self) {}
            fn unregister_agent(&mut self) {}
        }
        let mut domain = BluetoothDomain::with_background_provider(
            Box::new(StaticBluetooth(Arc::clone(&status))),
            path,
        );
        domain.events = Some(
            super::super::events::spawn_test_watch(
                "sleep 0.15; printf 'signal\\n'",
                "subscribeBluetoothStatus",
            )
            .expect("fake bluez watch spawns"),
        );
        let _ = domain.call("bluetoothStatus", &[]);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_initial = false;
        while !saw_initial && Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "bluetoothStatus" && event.value["enabled"] == true {
                    saw_initial = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_initial, "initial bluetooth status event missing");
        status.lock().unwrap().connected = true;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_connected = false;
        while !saw_connected && Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "bluetoothStatus" && event.value["connected"] == true {
                    saw_connected = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_connected, "bluez signal did not refresh status");
        let _ = std::fs::remove_dir_all(&store_dir);
    }
}
