use super::*;

/// Default provider using NetworkManager over `busctl` and `nmcli`.
pub struct SystemWifiProvider;

impl SystemWifiProvider {
    pub(super) fn devices(&mut self) -> Vec<String> {
        let Some(reply) = busctl_call(NM_SERVICE, NM_PATH, NM_IFACE, "GetDevices") else {
            return Vec::new();
        };
        reply
            .get("data")
            .and_then(|data| data.get(0))
            .and_then(Value::as_array)
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(|path| path.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn wifi_device(&mut self) -> Option<String> {
        for path in self.devices() {
            let Some(kind) = busctl_get(NM_SERVICE, &path, DEVICE_IFACE, "DeviceType")
                .as_ref()
                .and_then(as_u64)
            else {
                continue;
            };
            if kind == 2 {
                return Some(path);
            }
        }
        None
    }

    pub(super) fn nmcli_run(
        &mut self,
        args: &[&str],
        timeout_ms: u64,
    ) -> Result<CommandOutput, String> {
        run_bounded("nmcli", args, timeout_ms)
            .map_err(|error| format!("nmcli could not run: {error}"))
    }

    pub(super) fn profiles_for_ssid(&mut self, ssid: &str) -> Vec<String> {
        let Ok(output) = self.nmcli_run(&["-t", "-f", "NAME,TYPE", "connection", "show"], 5000)
        else {
            return Vec::new();
        };
        if !output.success && output.stdout.trim().is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for name in parse_wifi_profile_names(&output.stdout) {
            let Ok(detail) = self.nmcli_run(&["-t", "connection", "show", &name], 5000) else {
                continue;
            };
            if parse_profile_ssid(&detail.stdout).as_deref() == Some(ssid) {
                matches.push(name);
            }
        }
        matches
    }
}

impl WifiProvider for SystemWifiProvider {
    fn status(&mut self) -> WifiStatus {
        let Some(enabled) = busctl_get(NM_SERVICE, NM_PATH, NM_IFACE, "WirelessEnabled")
            .and_then(|value| value.as_bool())
        else {
            return WifiStatus::default();
        };
        if !enabled {
            return WifiStatus::default();
        }
        let connectivity = busctl_get(NM_SERVICE, NM_PATH, NM_IFACE, "Connectivity")
            .and_then(|value| as_u64(&value))
            .map(|index| connectivity_name(index as u32).to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let mut connected = false;
        let mut signal = 0i64;
        if let Some(path) = self.wifi_device() {
            if let Some(state) = busctl_get(NM_SERVICE, &path, DEVICE_IFACE, "State")
                .and_then(|value| as_u64(&value))
            {
                connected = state == 100;
            }
            if let Some(ap_path) =
                busctl_get(NM_SERVICE, &path, WIRELESS_IFACE, "ActiveAccessPoint")
                    .and_then(|value| value.as_str().map(str::to_string))
                && !ap_path.is_empty()
                && ap_path != "/"
                && let Some(strength) = busctl_get(NM_SERVICE, &ap_path, AP_IFACE, "Strength")
                    .and_then(|value| as_u64(&value))
            {
                signal = strength as i64;
            }
        }
        WifiStatus {
            enabled: true,
            connected,
            signal,
            connectivity,
        }
    }

    fn active_ssid(&mut self) -> Option<String> {
        let path = self.wifi_device()?;
        let ap_path = busctl_get(NM_SERVICE, &path, WIRELESS_IFACE, "ActiveAccessPoint")
            .and_then(|value| value.as_str().map(str::to_string))?;
        if ap_path.is_empty() || ap_path == "/" {
            return None;
        }
        let ssid = busctl_get(NM_SERVICE, &ap_path, AP_IFACE, "Ssid")?;
        let bytes: Vec<u8> = match &ssid {
            Value::Array(items) => items
                .iter()
                .filter_map(|item| as_u64(item).map(|n| n as u8))
                .collect(),
            Value::String(text) => decode_ssid_string(text),
            _ => return None,
        };
        let end = bytes
            .iter()
            .rposition(|byte| *byte != 0)
            .map(|index| index + 1)
            .unwrap_or(0);
        if end == 0 {
            return None;
        }
        String::from_utf8(bytes[..end].to_vec())
            .ok()
            .filter(|text| !text.is_empty())
    }

    fn set_enabled(&mut self, on: bool) {
        let _ = run_bounded(
            "nmcli",
            &["radio", "wifi", if on { "on" } else { "off" }],
            5000,
        );
    }

    fn scan_networks(&mut self) -> Vec<WifiNetwork> {
        match self.nmcli_run(
            &[
                "-t",
                "-f",
                "IN-USE,SSID,SIGNAL,SECURITY",
                "dev",
                "wifi",
                "list",
            ],
            5000,
        ) {
            Ok(output) => parse_scan_output(&output.stdout),
            Err(_) => Vec::new(),
        }
    }

    fn connect(&mut self, ssid: &str, password: Option<&str>) -> WifiActionResult {
        let result = self.connect_attempt(ssid, password);
        if result.ok {
            return result;
        }
        if password.is_some() {
            let names = self.profiles_for_ssid(ssid);
            if !names.is_empty() {
                for name in &names {
                    let _ = self.nmcli_run(&["connection", "delete", name], 5000);
                }
                return self.connect_attempt(ssid, password);
            }
        }
        result
    }

    fn rescan(&mut self) {
        let _ = run_bounded("nmcli", &["dev", "wifi", "rescan"], 5000);
    }

    fn saved_ssids(&mut self) -> Vec<String> {
        let Ok(output) = self.nmcli_run(&["-t", "-f", "NAME,TYPE", "connection", "show"], 5000)
        else {
            return Vec::new();
        };
        let mut ssids: Vec<String> = Vec::new();
        for name in parse_wifi_profile_names(&output.stdout) {
            let Ok(detail) = self.nmcli_run(&["-t", "connection", "show", &name], 5000) else {
                continue;
            };
            if let Some(ssid) = parse_profile_ssid(&detail.stdout)
                && !ssid.is_empty()
                && !ssids.contains(&ssid)
            {
                ssids.push(ssid);
            }
        }
        ssids
    }

    fn forget(&mut self, ssid: &str) -> WifiActionResult {
        let names = self.profiles_for_ssid(ssid);
        if names.is_empty() {
            return WifiActionResult::err("no saved network with that SSID");
        }
        for name in names {
            match self.nmcli_run(&["connection", "delete", &name], 5000) {
                Ok(output) if output.success => {}
                _ => return WifiActionResult::err(format!("failed to delete {name}")),
            }
        }
        WifiActionResult::ok()
    }

    fn disconnect(&mut self) -> WifiActionResult {
        let Ok(output) = self.nmcli_run(
            &["-t", "-f", "DEVICE,TYPE", "connection", "show", "--active"],
            5000,
        ) else {
            return WifiActionResult::ok();
        };
        let Some(device) = parse_active_wifi_device(&output.stdout) else {
            return WifiActionResult::ok();
        };
        match self.nmcli_run(&["dev", "disconnect", &device], 5000) {
            Ok(output) if output.success => WifiActionResult::ok(),
            Ok(output) => {
                let status = output.exit_code.unwrap_or(-1);
                WifiActionResult::err(format!("disconnect failed ({status})"))
            }
            Err(_) => WifiActionResult::err("disconnect failed (-1)"),
        }
    }
}

impl SystemWifiProvider {
    pub(super) fn connect_attempt(
        &mut self,
        ssid: &str,
        password: Option<&str>,
    ) -> WifiActionResult {
        let mut args: Vec<&str> = vec!["dev", "wifi", "connect", ssid];
        if let Some(password) = password {
            args.push("password");
            args.push(password);
        }
        let timeout_ms = if password.is_some() { 15_000 } else { 30_000 };
        match self.nmcli_run(&args, timeout_ms) {
            Ok(output) if output.success => WifiActionResult::ok(),
            Ok(output) if output.timed_out => WifiActionResult::err("Connection timed out"),
            Ok(output) => {
                let status = output.exit_code.unwrap_or(-1);
                WifiActionResult::err(nmcli_detail(&output.stderr, &output.stdout, status))
            }
            Err(error) => WifiActionResult::err(error),
        }
    }
}

pub(super) fn decode_ssid_string(text: &str) -> Vec<u8> {
    // busctl prints `ay` as a byte array in JSON; some builds print a base64
    // string. Base64 bytes decode to SSID text when that happens.
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4)
        || bytes
            .iter()
            .any(|byte| !alphabet.contains(byte) && *byte != b'=' && *byte != b'\n')
    {
        return text.as_bytes().to_vec();
    }
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for byte in bytes.iter().copied() {
        if byte == b'=' || byte == b'\n' {
            continue;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return text.as_bytes().to_vec(),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    if out.is_empty() {
        text.as_bytes().to_vec()
    } else {
        out
    }
}

pub(super) enum WifiJob {
    Status,
    Rescan,
    Scan,
    Saved,
    Connect {
        ssid: String,
        password: Option<String>,
    },
    Disconnect,
    Forget {
        ssid: String,
    },
    SetEnabled(bool),
}

pub(super) enum WifiDone {
    Status(WifiStatus, Option<String>),
    Saved(Vec<String>),
    Scan(Vec<WifiNetwork>),
    Action(WifiActionResult),
    None,
}

pub(super) struct WifiJobResult {
    pub(super) op: &'static str,
    pub(super) done: WifiDone,
}

pub(super) struct BackgroundWifi {
    pub(super) sender: Sender<WifiJob>,
    pub(super) receiver: Receiver<WifiJobResult>,
    pub(super) pending: BTreeSet<&'static str>,
    pub(super) status: WifiStatus,
    pub(super) active_ssid: Option<String>,
    pub(super) networks: Vec<WifiNetwork>,
    pub(super) saved: Vec<String>,
    pub(super) scanning: bool,
    pub(super) pending_action: Option<String>,
    pub(super) wake: Option<crate::domains::events::WakeFlag>,
}

impl BackgroundWifi {
    pub(super) fn new(
        provider: Box<dyn WifiProvider>,
        wake: Option<crate::domains::events::WakeFlag>,
    ) -> Self {
        let (job_tx, job_rx) = channel::<WifiJob>();
        let (done_tx, done_rx) = channel::<WifiJobResult>();
        let worker_wake = wake.clone();
        let mut provider = provider;
        std::thread::Builder::new()
            .name("tinshell-wifi-worker".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let (op, done) = match job {
                        WifiJob::Status => {
                            let status = provider.status();
                            let ssid = provider.active_ssid();
                            ("status", WifiDone::Status(status, ssid))
                        }
                        WifiJob::Rescan => {
                            provider.rescan();
                            ("rescan", WifiDone::None)
                        }
                        WifiJob::Scan => ("scan", WifiDone::Scan(provider.scan_networks())),
                        WifiJob::Saved => ("saved", WifiDone::Saved(provider.saved_ssids())),
                        WifiJob::Connect { ssid, password } => (
                            "connect",
                            WifiDone::Action(provider.connect(&ssid, password.as_deref())),
                        ),
                        WifiJob::Disconnect => {
                            ("disconnect", WifiDone::Action(provider.disconnect()))
                        }
                        WifiJob::Forget { ssid } => {
                            ("forget", WifiDone::Action(provider.forget(&ssid)))
                        }
                        WifiJob::SetEnabled(on) => {
                            provider.set_enabled(on);
                            ("enable", WifiDone::None)
                        }
                    };
                    if done_tx.send(WifiJobResult { op, done }).is_err() {
                        break;
                    }
                    if let Some(wake) = &worker_wake {
                        wake.signal();
                    }
                }
            })
            .ok();
        Self {
            sender: job_tx,
            receiver: done_rx,
            pending: BTreeSet::new(),
            status: WifiStatus::default(),
            active_ssid: None,
            networks: Vec::new(),
            saved: Vec::new(),
            scanning: false,
            pending_action: None,
            wake,
        }
    }

    pub(super) fn queue(&mut self, op: &'static str, job: WifiJob) -> bool {
        if !matches!(job, WifiJob::SetEnabled(_)) && !self.pending.insert(op) {
            return false;
        }
        if matches!(job, WifiJob::Scan) {
            self.scanning = true;
        }
        if matches!(
            job,
            WifiJob::Connect { .. } | WifiJob::Disconnect | WifiJob::Forget { .. }
        ) {
            self.pending_action = Some(op.to_string());
        }
        let _ = self.sender.send(job);
        true
    }

    pub(super) fn snapshot(&self) -> Value {
        let status = serde_json::to_value(&self.status).unwrap_or(Value::Null);
        let networks = serde_json::to_value(&self.networks).unwrap_or(Value::Null);
        let saved = serde_json::to_value(&self.saved).unwrap_or(Value::Null);
        serde_json::json!({
            "status": status,
            "activeSsid": self.active_ssid,
            "networks": networks,
            "saved": saved,
            "scanning": self.scanning,
            "pendingAction": self.pending_action,
        })
    }
}
