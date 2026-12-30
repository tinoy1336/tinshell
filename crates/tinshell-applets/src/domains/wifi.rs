//! Wifi applet backend domain.
//!
//! Status comes from NetworkManager D-Bus properties when available; menu operations drive `nmcli`, and parsers and error wording keep menus, probes and scripts on the same values.

use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, Sender, channel};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::{CommandOutput, run_bounded};
use super::{Domain, DomainEvent, unknown};

const NM_SERVICE: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_IFACE: &str = "org.freedesktop.NetworkManager";
const DEVICE_IFACE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS_IFACE: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP_IFACE: &str = "org.freedesktop.NetworkManager.AccessPoint";
const CONNECTIVITY: [&str; 5] = ["unknown", "none", "portal", "limited", "full"];

mod domain;
mod parse;
mod provider;

pub use domain::*;
pub use parse::*;
pub use provider::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    struct FakeWifi {
        status: WifiStatus,
        ssid: Option<String>,
        networks: Vec<WifiNetwork>,
        saved: Vec<String>,
        connect_result: WifiActionResult,
        forget_result: WifiActionResult,
        disconnect_result: WifiActionResult,
        log: Vec<String>,
    }

    impl Default for FakeWifi {
        fn default() -> Self {
            Self {
                status: WifiStatus::default(),
                ssid: None,
                networks: Vec::new(),
                saved: Vec::new(),
                connect_result: WifiActionResult::ok(),
                forget_result: WifiActionResult::ok(),
                disconnect_result: WifiActionResult::ok(),
                log: Vec::new(),
            }
        }
    }

    impl WifiProvider for FakeWifi {
        fn status(&mut self) -> WifiStatus {
            self.status.clone()
        }
        fn active_ssid(&mut self) -> Option<String> {
            self.ssid.clone()
        }
        fn set_enabled(&mut self, on: bool) {
            self.log.push(format!("enable={on}"));
        }
        fn scan_networks(&mut self) -> Vec<WifiNetwork> {
            self.networks.clone()
        }
        fn connect(&mut self, ssid: &str, password: Option<&str>) -> WifiActionResult {
            self.log.push(format!("connect={ssid}:{password:?}"));
            self.connect_result.clone()
        }
        fn rescan(&mut self) {
            self.log.push("rescan".to_string());
        }
        fn saved_ssids(&mut self) -> Vec<String> {
            self.saved.clone()
        }
        fn forget(&mut self, ssid: &str) -> WifiActionResult {
            self.log.push(format!("forget={ssid}"));
            self.forget_result.clone()
        }
        fn disconnect(&mut self) -> WifiActionResult {
            self.log.push("disconnect".to_string());
            self.disconnect_result.clone()
        }
    }

    #[test]
    fn split_terse_handles_escaped_colons_and_backslashes() {
        assert_eq!(split_terse("a:b\\:c:d\\\\e"), vec!["a", "b:c", "d\\e"]);
        assert_eq!(split_terse("x\\ny:z"), vec!["x\\ny", "z"]);
        assert_eq!(unescape_terse("a\\:b"), "a:b");
    }

    #[test]
    fn scan_output_merges_duplicate_ssids_in_first_seen_order() {
        let output =
            ":Cafe\\:Net:40:WPA2\n:Cafe\\:Net:70:\n*:Home:80:WPA3\n:Home:20:WPA2\n::10:WPA2\n";
        let nets = parse_scan_output(output);
        assert_eq!(
            nets,
            vec![
                WifiNetwork {
                    ssid: "Cafe:Net".into(),
                    signal: 70,
                    security: "WPA2".into(),
                    in_use: false,
                },
                WifiNetwork {
                    ssid: "Home".into(),
                    signal: 80,
                    security: "WPA3".into(),
                    in_use: true,
                },
            ]
        );
    }

    #[test]
    fn in_use_ap_wins_even_with_lower_signal() {
        let nets = parse_scan_output(":Net:90:WPA2\n*:Net:20:WPA2\n");
        assert_eq!(nets[0].signal, 20);
        assert!(nets[0].in_use);
        assert_eq!(nets[0].security, "WPA2");
    }

    #[test]
    fn connectivity_enum_names_match_network_manager() {
        assert_eq!(connectivity_name(0), "unknown");
        assert_eq!(connectivity_name(1), "none");
        assert_eq!(connectivity_name(2), "portal");
        assert_eq!(connectivity_name(3), "limited");
        assert_eq!(connectivity_name(4), "full");
        assert_eq!(connectivity_name(9), "unknown");
    }

    #[test]
    fn nmcli_detail_prefers_error_line_and_truncates() {
        assert_eq!(
            nmcli_detail("Error: Secrets were required\nother", "stdout line", 4),
            "Secrets were required"
        );
        assert_eq!(nmcli_detail("", "first line\nsecond", 3), "first line");
        assert_eq!(nmcli_detail("", "", 3), "nmcli exit 3");
        let long = format!("Error: {}", "a".repeat(200));
        let detail = nmcli_detail(&long, "", 1);
        assert_eq!(detail.chars().count(), 120);
        assert!(detail.ends_with('…'));
    }

    #[test]
    fn profile_parsers_read_names_and_ssids() {
        let names = "Home:802-11-wireless\nWired:802-3-ethernet\nOffice:802-11-wireless\n";
        assert_eq!(
            parse_wifi_profile_names(names),
            vec!["Home".to_string(), "Office".to_string()]
        );
        assert_eq!(
            parse_profile_ssid("802-11-wireless.ssid:Cafe\\:Net\n802-11-wireless.mode:infra"),
            Some("Cafe:Net".to_string())
        );
        assert_eq!(parse_profile_ssid("802-11-wireless.mode:infra"), None);
        assert_eq!(
            parse_active_wifi_device("wlan0:802-11-wireless\neth0:802-3-ethernet\n"),
            Some("wlan0".to_string())
        );
        assert_eq!(parse_active_wifi_device("eth0:802-3-ethernet"), None);
    }

    #[test]
    fn domain_members_forward_arguments_and_errors() {
        let fake = FakeWifi {
            status: WifiStatus {
                enabled: true,
                connected: true,
                signal: 82,
                connectivity: "full".into(),
            },
            ssid: Some("Home".into()),
            networks: vec![WifiNetwork {
                ssid: "Home".into(),
                signal: 82,
                security: "WPA2".into(),
                in_use: true,
            }],
            saved: vec!["Home".into()],
            ..Default::default()
        };
        let mut domain = WifiDomain::with_provider(Box::new(fake));
        assert_eq!(
            domain.call("wifiStatus", &[]).unwrap(),
            json!({"enabled": true, "connected": true, "signal": 82, "connectivity": "full"})
        );
        assert_eq!(domain.call("activeWifiSsid", &[]).unwrap(), json!("Home"));
        assert_eq!(
            domain.call("scanWifiNetworks", &[]).unwrap(),
            json!([{"ssid": "Home", "signal": 82, "security": "WPA2", "inUse": true}])
        );
        assert_eq!(domain.call("savedSsidList", &[]).unwrap(), json!(["Home"]));
        assert_eq!(
            domain.call("setWifiEnabled", &[json!(true)]).unwrap(),
            Value::Null
        );
        assert_eq!(
            domain
                .call("connectWifi", &[json!("Home"), json!("pw")])
                .unwrap(),
            json!({"ok": true})
        );
        assert_eq!(
            domain.call("forgetWifiNetwork", &[json!("Home")]).unwrap(),
            json!({"ok": true})
        );
        assert_eq!(domain.call("rescanWifi", &[]).unwrap(), Value::Null);
        assert_eq!(
            domain.call("disconnectWifi", &[]).unwrap(),
            json!({"ok": true})
        );
        assert_eq!(
            domain.call("subscribeWifiStatus", &[]).unwrap_err().kind,
            AppletErrorKind::NoSample
        );
        assert_eq!(
            domain.call("setWifiEnabled", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("connectWifi", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain
                .call("forgetWifiNetwork", &[json!(5)])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("bogus", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }

    #[test]
    fn watch_event_is_delivered_and_requests_a_fresh_probe() {
        let watch =
            crate::domains::events::spawn_test_watch("printf 'signal\\n'", "subscribeWifiStatus")
                .expect("fake watch spawns");
        let mut domain = WifiDomain {
            inner: None,
            events: Some(watch),
            refresh_probe: false,
            wake: None,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut events = Vec::new();
        while events.is_empty() && std::time::Instant::now() < deadline {
            events = domain.take_events();
            if events.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "subscribeWifiStatus");
        assert_eq!(events[0].value, json!({"event": [true]}));
        assert!(domain.refresh_probe);
    }

    #[test]
    fn error_results_serialize_optional_error() {
        assert_eq!(
            serde_json::to_value(WifiActionResult::err("Connect failed")).unwrap(),
            json!({"ok": false, "error": "Connect failed"})
        );
        assert_eq!(
            serde_json::to_value(WifiActionResult::ok()).unwrap(),
            json!({"ok": true})
        );
    }
    struct BgWifi {
        status: std::sync::Arc<std::sync::Mutex<WifiStatus>>,
        networks: Vec<WifiNetwork>,
        saved: Vec<String>,
        scan_started: std::sync::mpsc::Sender<()>,
        scan_release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        scan_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl WifiProvider for BgWifi {
        fn status(&mut self) -> WifiStatus {
            self.status.lock().unwrap().clone()
        }
        fn active_ssid(&mut self) -> Option<String> {
            Some("Home".to_string())
        }
        fn set_enabled(&mut self, _on: bool) {}
        fn scan_networks(&mut self) -> Vec<WifiNetwork> {
            self.scan_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = self.scan_started.send(());
            let _ = self
                .scan_release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2));
            self.networks.clone()
        }
        fn connect(&mut self, _ssid: &str, _password: Option<&str>) -> WifiActionResult {
            WifiActionResult::ok()
        }
        fn rescan(&mut self) {}
        fn saved_ssids(&mut self) -> Vec<String> {
            self.saved.clone()
        }
        fn forget(&mut self, _ssid: &str) -> WifiActionResult {
            WifiActionResult::ok()
        }
        fn disconnect(&mut self) -> WifiActionResult {
            WifiActionResult::ok()
        }
    }

    fn network(ssid: &str, signal: i64) -> WifiNetwork {
        WifiNetwork {
            ssid: ssid.to_string(),
            signal,
            security: "WPA2".to_string(),
            in_use: true,
        }
    }

    #[test]
    fn blocking_provider_scan_does_not_block_caller_and_emits_events() {
        use std::time::{Duration, Instant};
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let scan_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut domain = WifiDomain::with_background_provider(Box::new(BgWifi {
            status: std::sync::Arc::new(std::sync::Mutex::new(WifiStatus {
                enabled: true,
                connected: true,
                signal: 70,
                connectivity: "full".to_string(),
            })),
            networks: vec![network("Home", 70)],
            saved: vec!["Home".to_string()],
            scan_started: started_tx,
            scan_release: std::sync::Mutex::new(release_rx),
            scan_calls: std::sync::Arc::clone(&scan_calls),
        }));
        let began = Instant::now();
        assert_eq!(domain.call("scanWifiNetworks", &[]).unwrap(), json!([]));
        assert!(
            began.elapsed() < Duration::from_millis(150),
            "scanWifiNetworks blocked caller for {:?}",
            began.elapsed()
        );
        assert_eq!(domain.call("scanWifiNetworks", &[]).unwrap(), json!([]));
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("scan worker started");
        assert_eq!(
            scan_calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "duplicate scan job was queued"
        );
        let snapshot = domain.call("wifiSnapshot", &[]).unwrap();
        assert_eq!(snapshot["scanning"], true);
        let began = Instant::now();
        let connect = domain
            .call("connectWifi", &[json!("Home"), Value::Null])
            .unwrap();
        assert_eq!(connect["pending"], true);
        assert!(began.elapsed() < Duration::from_millis(150));
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while !events
            .iter()
            .any(|event: &DomainEvent| event.member == "wifiActionResult")
            && Instant::now() < deadline
        {
            events.extend(domain.take_events());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            events.iter().any(|event| {
                event.member == "scanWifiNetworks"
                    && event.value[0]["ssid"] == "Home"
                    && event.value[0]["signal"] == 70
            }),
            "scan event missing: {events:?}"
        );
        assert!(
            events.iter().any(|event| {
                event.member == "wifiActionResult"
                    && event.value["action"] == "connect"
                    && event.value["ok"] == true
            }),
            "action event missing: {events:?}"
        );
    }

    #[test]
    fn scripted_nm_signal_refreshes_cached_wifi_status() {
        use std::sync::Arc;
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        let status = Arc::new(Mutex::new(WifiStatus {
            enabled: true,
            connected: false,
            signal: 10,
            connectivity: "full".to_string(),
        }));
        struct StaticStatus(Arc<Mutex<WifiStatus>>);
        impl WifiProvider for StaticStatus {
            fn status(&mut self) -> WifiStatus {
                self.0.lock().unwrap().clone()
            }
            fn active_ssid(&mut self) -> Option<String> {
                None
            }
            fn set_enabled(&mut self, _on: bool) {}
            fn scan_networks(&mut self) -> Vec<WifiNetwork> {
                Vec::new()
            }
            fn connect(&mut self, _ssid: &str, _password: Option<&str>) -> WifiActionResult {
                WifiActionResult::ok()
            }
            fn rescan(&mut self) {}
            fn saved_ssids(&mut self) -> Vec<String> {
                Vec::new()
            }
            fn forget(&mut self, _ssid: &str) -> WifiActionResult {
                WifiActionResult::ok()
            }
            fn disconnect(&mut self) -> WifiActionResult {
                WifiActionResult::ok()
            }
        }
        let mut domain =
            WifiDomain::with_background_provider(Box::new(StaticStatus(Arc::clone(&status))));
        domain.events = Some(
            crate::domains::events::spawn_test_watch(
                "sleep 0.08; printf 'signal\\n'",
                "subscribeWifiStatus",
            )
            .expect("fake nm watch spawns"),
        );
        let _ = domain.call("wifiStatus", &[]);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_10 = false;
        while !saw_10 && Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "wifiStatus" && event.value["signal"] == 10 {
                    saw_10 = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_10, "initial status event missing");
        status.lock().unwrap().connected = true;
        status.lock().unwrap().signal = 77;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_77 = false;
        while !saw_77 && Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "wifiStatus"
                    && event.value["signal"] == 77
                    && event.value["connected"] == true
                {
                    saw_77 = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_77, "watcher signal did not refresh wifiStatus");
    }

    #[test]
    fn repeated_enable_mutations_queue_in_order_and_report_latest_status() {
        struct ToggleWifi {
            enabled: std::sync::Arc<std::sync::Mutex<bool>>,
            log: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
        }

        impl WifiProvider for ToggleWifi {
            fn status(&mut self) -> WifiStatus {
                WifiStatus {
                    enabled: *self.enabled.lock().unwrap(),
                    connected: false,
                    signal: 0,
                    connectivity: "none".to_string(),
                }
            }
            fn active_ssid(&mut self) -> Option<String> {
                None
            }
            fn set_enabled(&mut self, on: bool) {
                self.log.lock().unwrap().push(on);
                *self.enabled.lock().unwrap() = on;
            }
            fn scan_networks(&mut self) -> Vec<WifiNetwork> {
                Vec::new()
            }
            fn connect(&mut self, _ssid: &str, _password: Option<&str>) -> WifiActionResult {
                WifiActionResult::ok()
            }
            fn rescan(&mut self) {}
            fn saved_ssids(&mut self) -> Vec<String> {
                Vec::new()
            }
            fn forget(&mut self, _ssid: &str) -> WifiActionResult {
                WifiActionResult::ok()
            }
            fn disconnect(&mut self) -> WifiActionResult {
                WifiActionResult::ok()
            }
        }

        let enabled = std::sync::Arc::new(std::sync::Mutex::new(false));
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut domain = WifiDomain::with_background_provider(Box::new(ToggleWifi {
            enabled: std::sync::Arc::clone(&enabled),
            log: std::sync::Arc::clone(&log),
        }));
        assert_eq!(
            domain.call("setWifiEnabled", &[json!(true)]).unwrap(),
            Value::Null
        );
        assert_eq!(
            domain.call("setWifiEnabled", &[json!(false)]).unwrap(),
            Value::Null
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut saw_final = false;
        while !saw_final && std::time::Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "wifiStatus" && event.value["enabled"] == false {
                    saw_final = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(log.lock().unwrap().as_slice(), &[true, false]);
        assert!(saw_final, "latest enabled status event missing");
    }
}
