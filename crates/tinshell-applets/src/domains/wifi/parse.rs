use super::*;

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

pub(super) fn busctl_get(service: &str, path: &str, iface: &str, prop: &str) -> Option<Value> {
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

pub(super) fn busctl_call(service: &str, path: &str, iface: &str, method: &str) -> Option<Value> {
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

pub(super) fn as_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_f64().map(|n| n as u64))
}
