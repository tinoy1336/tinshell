//! Bluetooth applet backend domain.
//!
//! BlueZ does not remember adapter power across reboots, so the `bluetooth` state store re-applies the choice at startup; device enumeration keeps stable menu order.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_paths::{Paths, SystemEnv};
use tinshell_state::{StateKey, StateStore};

pub use super::bluetooth_agent::{
    AGENT_CAPABILITY, AGENT_MANAGER, AGENT_PATH, AGENT_XML, AgentCall, AgentLink, BlueZAgent,
    SystemAgentBus, agent_reply,
};
use super::bluetooth_rate::BluetoothRateSampler;
pub use super::bluetooth_rate::{
    BluetoothRateProvider, BluetoothRateState, BluetoothRateTracker, HciRateProvider,
    RATE_DEFAULT_FLOOR, RATE_DEFAULT_WINDOW_SECONDS, RATE_POLL_INTERVAL_MS,
};
use super::fs::run_bounded;
use super::network::NetScale;
use super::{Domain, DomainEvent, unknown};

pub const BLUEZ: &str = "org.bluez";
pub const BLUEZ_ROOT: &str = "/org/bluez";
pub const ADAPTER_PATH: &str = "/org/bluez/hci0";
pub const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
pub const DEVICE_IFACE: &str = "org.bluez.Device1";
pub const STORE_APP: &str = "bluetooth";
pub const STORE_KEY: &str = "bluetoothEnabled";

mod background;
mod domain;
mod provider;

use background::*;
pub use domain::*;
pub use provider::*;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::bluetooth_rate::{HciDevInfo, HciDevStats};
    use serde_json::json;
    use std::time::Duration;
    use tinshell_services::dbus::DbusValue;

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

    type SharedRateCounters = std::sync::Arc<std::sync::Mutex<(Option<(u32, u32)>, f64)>>;

    struct FakeRateProvider {
        shared: SharedRateCounters,
    }

    impl BluetoothRateProvider for FakeRateProvider {
        fn read_counters(&mut self) -> Option<(u32, u32)> {
            self.shared.lock().unwrap().0
        }

        fn now_us(&mut self) -> f64 {
            self.shared.lock().unwrap().1
        }
    }

    #[test]
    fn hci_dev_info_layout_matches_linux_uapi() {
        assert_eq!(std::mem::size_of::<HciDevStats>(), 40);
        assert_eq!(std::mem::size_of::<HciDevInfo>(), 92);
        assert_eq!(std::mem::offset_of!(HciDevInfo, stat), 52);
        assert_eq!(std::mem::offset_of!(HciDevStats, byte_rx), 32);
        assert_eq!(std::mem::offset_of!(HciDevStats, byte_tx), 36);
    }

    #[test]
    fn rate_tracker_seeds_deltas_and_scales_against_floor() {
        let mut tracker = BluetoothRateTracker::new();
        let scale = NetScale::default();
        assert_eq!(
            tracker.tick(1000, 2000, 1_000_000.0, scale),
            BluetoothRateState::default()
        );
        let state = tracker.tick(2000, 3000, 3_000_000.0, scale);
        assert_eq!(state.down, 4000.0);
        assert_eq!(state.up, 4000.0);
        assert_eq!(state.down_ring, 4.0);
        assert_eq!(state.up_ring, 4.0);
        let zero = tracker.tick(2000, 3000, 4_000_000.0, scale);
        assert_eq!(zero.down, 0.0);
        assert_eq!(zero.up, 0.0);
        assert_eq!(zero.down_ring, 0.0);
        assert_eq!(zero.up_ring, 0.0);
    }

    #[test]
    fn rate_tracker_handles_32_bit_wrap_and_controller_reset() {
        let mut tracker = BluetoothRateTracker::new();
        let scale = NetScale {
            floor: 1000.0,
            window_seconds: 1.5,
        };
        let prev = u32::MAX - 99;
        tracker.tick(prev, prev, 0.0, scale);
        let wrapped = tracker.tick(100, 100, 1_000_000.0, scale);
        // Delta is 200 bytes over 1 s = 1600 bits/s on each counter.
        assert_eq!(wrapped.down, 1600.0);
        assert_eq!(wrapped.up, 1600.0);
        assert_eq!(wrapped.down_ring, 100.0);
        assert_eq!(wrapped.up_ring, 100.0);

        let mut reset = BluetoothRateTracker::new();
        reset.tick(5000, 5000, 0.0, scale);
        let zero = reset.tick(100, 100, 1_000_000.0, scale);
        assert_eq!(zero, BluetoothRateState::default());
        let next = reset.tick(200, 200, 2_000_000.0, scale);
        // Reset re-seeded at 100, so the next sample is an 800 bits/s delta.
        assert_eq!(next.down, 800.0);
        assert_eq!(next.down_ring, 80.0);
    }

    #[test]
    fn rate_tracker_windowed_max_ages_and_floor_keeps_ceiling() {
        let mut tracker = BluetoothRateTracker::new();
        let scale = NetScale {
            floor: 1000.0,
            window_seconds: 3.0,
        };
        tracker.tick(0, 0, 0.0, scale);
        let peak = tracker.tick(1_250_000, 0, 1_000_000.0, scale);
        assert_eq!(peak.down, 10_000_000.0);
        assert_eq!(peak.down_ring, 100.0);
        let smaller = tracker.tick(1_375_000, 0, 2_000_000.0, scale);
        assert_eq!(smaller.down, 1_000_000.0);
        assert_eq!(smaller.down_ring, 10.0);
        let after = tracker.tick(1_500_000, 0, 3_000_000.0, scale);
        assert_eq!(after.down, 1_000_000.0);
        assert_eq!(after.down_ring, 100.0);
        tracker.invalidate();
        tracker.tick(0, 0, 0.0, scale);
        let floored = tracker.tick(125, 0, 1_000_000.0, scale);
        assert_eq!(floored.down, 1000.0);
        assert_eq!(floored.down_ring, 100.0);
    }

    #[test]
    fn domain_rate_member_serializes_camel_case_and_clears_when_unavailable() {
        let shared = std::sync::Arc::new(std::sync::Mutex::new((Some((1000, 2000)), 0.0)));
        let mut domain = BluetoothDomain::with_rate_provider(Box::new(FakeRateProvider {
            shared: std::sync::Arc::clone(&shared),
        }));
        let scale = json!({"floor": 1000.0, "windowSeconds": 1.5});
        assert_eq!(
            domain
                .call("bluetoothRate", std::slice::from_ref(&scale))
                .unwrap(),
            json!({"down": 0.0, "up": 0.0, "downRing": 0.0, "upRing": 0.0})
        );
        {
            let mut state = shared.lock().unwrap();
            state.0 = Some((2000, 4000));
            state.1 = 1_000_000.0;
        }
        assert_eq!(
            domain.call("bluetoothRate", &[scale]).unwrap(),
            json!({"down": 8000.0, "up": 16000.0, "downRing": 100.0, "upRing": 100.0})
        );
        {
            let mut state = shared.lock().unwrap();
            state.0 = None;
            state.1 = 2_000_000.0;
        }
        assert_eq!(
            domain.call("bluetoothRate", &[]).unwrap(),
            json!({"down": 0.0, "up": 0.0, "downRing": 0.0, "upRing": 0.0})
        );
        {
            let mut state = shared.lock().unwrap();
            state.0 = Some((50, 75));
            state.1 = 3_000_000.0;
        }
        // The first sample after unavailable re-seeds instead of using the
        // old baseline.
        assert_eq!(
            domain.call("bluetoothRate", &[]).unwrap(),
            json!({"down": 0.0, "up": 0.0, "downRing": 0.0, "upRing": 0.0})
        );
        {
            let mut state = shared.lock().unwrap();
            state.0 = Some((150, 275));
            state.1 = 4_000_000.0;
        }
        assert_eq!(
            domain.call("bluetoothRate", &[]).unwrap(),
            json!({"down": 800.0, "up": 1600.0, "downRing": 1.0, "upRing": 2.0})
        );
        assert_eq!(
            domain
                .call("bluetoothRate", &[json!("bad")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
}
