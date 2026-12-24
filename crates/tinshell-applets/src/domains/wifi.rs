//! Wifi applet backend domain.
//!
//! Status comes from NetworkManager D-Bus properties when available; menu
//! operations drive `nmcli`. Parsers and error wording keep menus, probes and scripts on the same values.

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiStatus {
    pub enabled: bool,
    pub connected: bool,
    pub signal: i64,
    pub connectivity: String,
}

impl Default for WifiStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            connected: false,
            signal: 0,
            connectivity: "none".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: i64,
    pub security: String,
    pub in_use: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiActionResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl WifiActionResult {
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

/// Map a NetworkManager connectivity enum value to its string name.
pub fn connectivity_name(value: u32) -> &'static str {
    CONNECTIVITY
        .get(value as usize)
        .copied()
        .unwrap_or("unknown")
}

/// Split one `nmcli -t` line on unescaped colons. `\:` becomes `:`, `\\`
/// becomes `\`, and any other escaped character keeps both characters.
pub fn split_terse(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            i += 2;
            match next {
                ':' => current.push(':'),
                '\\' => current.push('\\'),
                other => {
                    current.push('\\');
                    current.push(other);
                }
            }
            continue;
        }
        if ch == ':' {
            parts.push(std::mem::take(&mut current));
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }
    parts.push(current);
    parts
}

/// Unescape one terse value.
pub fn unescape_terse(value: &str) -> String {
    split_terse(value).join(":")
}

/// Parse `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY dev wifi list`, merging
/// duplicate SSIDs by keeping the in-use or strongest access point.
pub fn parse_scan_output(stdout: &str) -> Vec<WifiNetwork> {
    let mut networks: Vec<WifiNetwork> = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts = split_terse(line);
        let in_use = parts.first().map(String::as_str).unwrap_or("");
        let ssid = parts.get(1).map(String::as_str).unwrap_or("");
        let signal_str = parts.get(2).map(String::as_str).unwrap_or("0");
        let security = parts.get(3).cloned().unwrap_or_default();
        if ssid.is_empty() {
            continue;
        }
        let sig = signal_str.trim().parse::<i64>().unwrap_or(0);
        if let Some(existing) = networks.iter_mut().find(|network| network.ssid == ssid) {
            if in_use == "*" || (sig > existing.signal && !existing.in_use) {
                existing.in_use = existing.in_use || in_use == "*";
                existing.signal = sig;
                if existing.security.is_empty() {
                    existing.security = security;
                }
            }
        } else {
            networks.push(WifiNetwork {
                ssid: ssid.to_string(),
                signal: sig,
                security,
                in_use: in_use == "*",
            });
        }
    }
    networks
}

/// Format an `nmcli` failure as one bounded line. An `Error:` line wins over
/// the first non-empty line; an empty output falls back to the exit code.
pub fn nmcli_detail(stderr: &str, stdout: &str, exit: i32) -> String {
    let combined = format!("{stderr}\n{stdout}");
    let lines: Vec<&str> = combined
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let chosen = lines
        .iter()
        .find(|line| line.starts_with("Error:"))
        .copied()
        .or_else(|| lines.first().copied())
        .unwrap_or("");
    let text = chosen
        .strip_prefix("Error:")
        .map(|rest| rest.trim_start())
        .unwrap_or(chosen);
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return format!("nmcli exit {exit}");
    }
    if collapsed.chars().count() > 120 {
        let mut truncated: String = collapsed.chars().take(119).collect();
        truncated.push('…');
        truncated
    } else {
        collapsed
    }
}

/// Wifi profile NAMEs for saved 802-11-wireless connections.
pub fn parse_wifi_profile_names(stdout: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in stdout.lines() {
        let parts = split_terse(line);
        if parts.len() >= 2 && parts[1] == "802-11-wireless" {
            names.push(parts[0].clone());
        }
    }
    names
}

/// SSID value from `nmcli -t connection show <name>`.
pub fn parse_profile_ssid(stdout: &str) -> Option<String> {
    let prefix = "802-11-wireless.ssid:";
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            return Some(unescape_terse(rest));
        }
    }
    None
}

/// Active wifi device name from `nmcli -t -f DEVICE,TYPE connection show --active`.
pub fn parse_active_wifi_device(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let parts = split_terse(line);
        if let (Some(device), Some(kind)) = (parts.first(), parts.get(1))
            && !device.is_empty()
            && kind == "802-11-wireless"
        {
            return Some(device.clone());
        }
    }
    None
}

/// OS operations behind the wifi domain.
pub trait WifiProvider: Send {
    fn status(&mut self) -> WifiStatus;
    fn active_ssid(&mut self) -> Option<String>;
    fn set_enabled(&mut self, on: bool);
    fn scan_networks(&mut self) -> Vec<WifiNetwork>;
    fn connect(&mut self, ssid: &str, password: Option<&str>) -> WifiActionResult;
    fn rescan(&mut self);
    fn saved_ssids(&mut self) -> Vec<String>;
    fn forget(&mut self, ssid: &str) -> WifiActionResult;
    fn disconnect(&mut self) -> WifiActionResult;
}

fn busctl_get(service: &str, path: &str, iface: &str, prop: &str) -> Option<Value> {
    let output = run_bounded(
        "busctl",
        &["get-property", "--json=short", service, path, iface, prop],
        2000,
    )
    .ok()?;
    if !output.success {
        return None;
    }
    let parsed: Value = serde_json::from_str(&output.stdout).ok()?;
    parsed.get("data").cloned()
}

fn busctl_call(service: &str, path: &str, iface: &str, method: &str) -> Option<Value> {
    let output = run_bounded(
        "busctl",
        &["call", "--json=short", service, path, iface, method],
        2000,
    )
    .ok()?;
    if !output.success {
        return None;
    }
    serde_json::from_str(&output.stdout).ok()
}

fn as_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_f64().map(|n| n as u64))
}

/// Default provider using NetworkManager over `busctl` and `nmcli`.
pub struct SystemWifiProvider;

impl SystemWifiProvider {
    fn devices(&mut self) -> Vec<String> {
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

    fn wifi_device(&mut self) -> Option<String> {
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

    fn nmcli_run(&mut self, args: &[&str], timeout_ms: u64) -> Result<CommandOutput, String> {
        run_bounded("nmcli", args, timeout_ms)
            .map_err(|error| format!("nmcli could not run: {error}"))
    }

    fn profiles_for_ssid(&mut self, ssid: &str) -> Vec<String> {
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
    fn connect_attempt(&mut self, ssid: &str, password: Option<&str>) -> WifiActionResult {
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

fn decode_ssid_string(text: &str) -> Vec<u8> {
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

enum WifiJob {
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

enum WifiDone {
    Status(WifiStatus, Option<String>),
    Saved(Vec<String>),
    Scan(Vec<WifiNetwork>),
    Action(WifiActionResult),
    None,
}

struct WifiJobResult {
    op: &'static str,
    done: WifiDone,
}

struct BackgroundWifi {
    sender: Sender<WifiJob>,
    receiver: Receiver<WifiJobResult>,
    pending: BTreeSet<&'static str>,
    status: WifiStatus,
    active_ssid: Option<String>,
    networks: Vec<WifiNetwork>,
    saved: Vec<String>,
    scanning: bool,
    pending_action: Option<String>,
    wake: Option<super::events::WakeFlag>,
}

impl BackgroundWifi {
    fn new(provider: Box<dyn WifiProvider>, wake: Option<super::events::WakeFlag>) -> Self {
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
                        wake.store(true, std::sync::atomic::Ordering::SeqCst);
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

    fn queue(&mut self, op: &'static str, job: WifiJob) -> bool {
        if !self.pending.insert(op) {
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

    fn snapshot(&self) -> Value {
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

enum WifiInner {
    Inline(Box<dyn WifiProvider>),
    Background(BackgroundWifi),
}

#[derive(Default)]
pub struct WifiDomain {
    inner: Option<WifiInner>,
    events: Option<super::events::DbusWatch>,
    refresh_probe: bool,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const WifiDomain: WifiDomain = WifiDomain {
    inner: None,
    events: None,
    refresh_probe: false,
    wake: None,
};

impl WifiDomain {
    pub fn with_provider(provider: Box<dyn WifiProvider>) -> Self {
        Self {
            inner: Some(WifiInner::Inline(provider)),
            events: None,
            refresh_probe: false,
            wake: None,
        }
    }

    /// Build a domain that runs provider operations on a background worker.
    pub fn with_background_provider(provider: Box<dyn WifiProvider>) -> Self {
        Self {
            inner: Some(WifiInner::Background(BackgroundWifi::new(provider, None))),
            events: None,
            refresh_probe: false,
            wake: None,
        }
    }

    fn inline(&mut self) -> Option<&mut Box<dyn WifiProvider>> {
        match &mut self.inner {
            Some(WifiInner::Inline(provider)) => Some(provider),
            _ => None,
        }
    }

    fn background(&mut self) -> &mut BackgroundWifi {
        let wake = self.wake.clone();
        if !matches!(self.inner, Some(WifiInner::Background(_))) {
            let provider: Box<dyn WifiProvider> = match self.inner.take() {
                Some(WifiInner::Inline(provider)) => provider,
                _ => Box::new(SystemWifiProvider),
            };
            self.inner = Some(WifiInner::Background(BackgroundWifi::new(
                provider,
                wake.clone(),
            )));
        }
        if let Some(WifiInner::Background(background)) = &mut self.inner {
            background.wake = wake;
        }
        match self.inner.as_mut() {
            Some(WifiInner::Background(background)) => background,
            _ => unreachable!("background state was just installed"),
        }
    }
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

fn to_value<T: Serialize>(value: T, member: &str) -> Result<Value, AppletError> {
    serde_json::to_value(value).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("wifi {member}: {error}"),
    })
}

fn pending_result(member: &str) -> Value {
    serde_json::json!({"ok": true, "pending": true, "action": member})
}

impl Domain for WifiDomain {
    fn name(&self) -> &'static str {
        "wifi"
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake.clone());
        if let Some(WifiInner::Background(background)) = &mut self.inner {
            background.wake = Some(wake);
        }
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "wifiStatus",
            "activeWifiSsid",
            "wifiSnapshot",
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

    fn take_events(&mut self) -> Vec<super::DomainEvent> {
        if self.events.is_none() {
            self.events = super::events::spawn_dbus_watch(
                "org.freedesktop.NetworkManager",
                "subscribeWifiStatus",
                self.wake.clone(),
            );
        }
        let mut events = self
            .events
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default();
        if !events.is_empty() {
            self.refresh_probe = true;
            if let Some(WifiInner::Background(background)) = &mut self.inner {
                background.queue("status", WifiJob::Status);
            }
        }
        let mut done = Vec::new();
        if let Some(WifiInner::Background(background)) = &mut self.inner {
            while let Ok(result) = background.receiver.try_recv() {
                done.push(result);
            }
        }
        for result in done {
            let Some(WifiInner::Background(background)) = &mut self.inner else {
                break;
            };
            background.pending.remove(result.op);
            match result.done {
                WifiDone::Status(status, ssid) => {
                    background.status = status.clone();
                    background.active_ssid = ssid;
                    events.push(DomainEvent::new(
                        "wifiStatus",
                        to_value(status, "wifiStatus").unwrap_or(Value::Null),
                    ));
                }
                WifiDone::Scan(networks) => {
                    background.networks = networks.clone();
                    background.scanning = false;
                    events.push(DomainEvent::new(
                        "scanWifiNetworks",
                        to_value(networks, "scanWifiNetworks").unwrap_or(Value::Null),
                    ));
                }
                WifiDone::Saved(saved) => {
                    background.saved = saved.clone();
                    events.push(DomainEvent::new(
                        "savedSsidList",
                        to_value(saved, "savedSsidList").unwrap_or(Value::Null),
                    ));
                }
                WifiDone::Action(action) => {
                    background.pending_action = None;
                    let mut value = to_value(action, "wifiActionResult")
                        .unwrap_or_else(|_| serde_json::json!({"ok": false}));
                    if let Some(object) = value.as_object_mut() {
                        object.insert("action".to_string(), Value::String(result.op.to_string()));
                    }
                    events.push(DomainEvent::new("wifiActionResult", value));
                    background.queue("status", WifiJob::Status);
                }
                WifiDone::None => {
                    if result.op == "enable" {
                        background.queue("status", WifiJob::Status);
                    }
                }
            }
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "wifiStatus" => {
                if let Some(provider) = self.inline() {
                    let status = provider.status();
                    return to_value(status, member);
                }
                let background = self.background();
                background.queue("status", WifiJob::Status);
                Ok(to_value(background.status.clone(), member).unwrap_or(Value::Null))
            }
            "activeWifiSsid" => {
                if let Some(provider) = self.inline() {
                    let ssid = provider.active_ssid();
                    return Ok(match ssid {
                        Some(ssid) => Value::String(ssid),
                        None => Value::Null,
                    });
                }
                let background = self.background();
                Ok(match &background.active_ssid {
                    Some(ssid) => Value::String(ssid.clone()),
                    None => Value::Null,
                })
            }
            "wifiSnapshot" => {
                if self.inline().is_some() {
                    let provider = self.inline().unwrap();
                    let status = provider.status();
                    let networks = provider.scan_networks();
                    let saved = provider.saved_ssids();
                    return Ok(serde_json::json!({
                        "status": status,
                        "activeSsid": provider.active_ssid(),
                        "networks": networks,
                        "saved": saved,
                        "scanning": false,
                        "pendingAction": Value::Null,
                    }));
                }
                let background = self.background();
                Ok(background.snapshot())
            }
            "subscribeWifiStatus" => Err(AppletError {
                kind: AppletErrorKind::NoSample,
                message: "wifi subscribeWifiStatus is a stream member".to_string(),
            }),
            "setWifiEnabled" => {
                let Some(on) = args.first().and_then(Value::as_bool) else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "setWifiEnabled expects a boolean".to_string(),
                    });
                };
                if let Some(provider) = self.inline() {
                    provider.set_enabled(on);
                } else {
                    self.background().queue("enable", WifiJob::SetEnabled(on));
                }
                Ok(Value::Null)
            }
            "scanWifiNetworks" => {
                if let Some(provider) = self.inline() {
                    let networks = provider.scan_networks();
                    return to_value(networks, member);
                }
                let background = self.background();
                background.queue("scan", WifiJob::Scan);
                to_value(background.networks.clone(), member)
            }
            "connectWifi" => {
                let ssid = string_arg(args, 0, "ssid")?;
                let password = match args.get(1) {
                    None | Some(Value::Null) => None,
                    Some(Value::String(password)) => Some(password.clone()),
                    Some(_) => {
                        return Err(AppletError {
                            kind: AppletErrorKind::BadArg,
                            message: "password must be a string".to_string(),
                        });
                    }
                };
                if let Some(provider) = self.inline() {
                    let result = provider.connect(&ssid, password.as_deref());
                    return to_value(result, member);
                }
                self.background()
                    .queue("connect", WifiJob::Connect { ssid, password });
                Ok(pending_result(member))
            }
            "rescanWifi" => {
                if let Some(provider) = self.inline() {
                    provider.rescan();
                } else {
                    self.background().queue("rescan", WifiJob::Rescan);
                }
                Ok(Value::Null)
            }
            "savedSsidList" => {
                if let Some(provider) = self.inline() {
                    return to_value(provider.saved_ssids(), member);
                }
                let background = self.background();
                background.queue("saved", WifiJob::Saved);
                to_value(background.saved.clone(), member)
            }
            "forgetWifiNetwork" => {
                let ssid = string_arg(args, 0, "ssid")?;
                if let Some(provider) = self.inline() {
                    let result = provider.forget(&ssid);
                    return to_value(result, member);
                }
                self.background().queue("forget", WifiJob::Forget { ssid });
                Ok(pending_result(member))
            }
            "disconnectWifi" => {
                if let Some(provider) = self.inline() {
                    let result = provider.disconnect();
                    return to_value(result, member);
                }
                self.background().queue("disconnect", WifiJob::Disconnect);
                Ok(pending_result(member))
            }
            other => unknown("wifi", other),
        }
    }
}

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
}
