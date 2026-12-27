use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiMenuRowKind {
    Info {
        text: String,
        danger: bool,
    },
    Network {
        ssid: String,
        emoji: Option<String>,
        connecting: bool,
        lock: bool,
        check: bool,
        saved: bool,
        forget: bool,
        active: bool,
        signal: i64,
    },
    PasswordEntry {
        ssid: String,
        placeholder: String,
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiMenuRow {
    pub kind: WifiMenuRowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiMenuAction {
    Render,
    Connect {
        ssid: String,
        password: Option<String>,
    },
    Disconnect,
    Forget(String),
    ScanNotify(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiMenuState {
    pub enabled: bool,
    pub connected: bool,
    pub networks: Vec<WifiNetwork>,
    pub connecting: Option<String>,
    pub password_for: Option<String>,
    pub password_text: String,
    pub saved: Vec<String>,
    pub error: Option<String>,
    pub scanned: bool,
    pub scan_spun: bool,
}

impl WifiMenuState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn signal_glyph(&self, signal: i64, icons: &WifiIcons) -> String {
        if signal >= 75 {
            icons.menu_wifi_strong.clone()
        } else if signal >= 50 {
            icons.menu_wifi_good.clone()
        } else if signal >= 25 {
            icons.menu_wifi_fair.clone()
        } else {
            icons.menu_wifi_weak.clone()
        }
    }

    pub fn connected_glyph(&self, signal: i64, icons: &WifiIcons) -> String {
        if signal >= 75 {
            icons.connected_strong.clone()
        } else if signal >= 50 {
            icons.connected_good.clone()
        } else if signal >= 25 {
            icons.connected_fair.clone()
        } else {
            icons.connected_weak.clone()
        }
    }

    pub(super) fn tier(signal: i64) -> u8 {
        if signal >= 75 {
            3
        } else if signal >= 50 {
            2
        } else if signal >= 25 {
            1
        } else {
            0
        }
    }

    /// Renderer change key: only rendered state and signal tiers participate,
    /// so a poll that changes nothing leaves the rows alone.
    pub fn snapshot(&self) -> String {
        let mut saved = self.saved.clone();
        saved.sort();
        let nets: Vec<Value> = self
            .networks
            .iter()
            .map(|network| {
                serde_json::json!([
                    network.ssid,
                    network.in_use,
                    network.security,
                    Self::tier(network.signal)
                ])
            })
            .collect();
        serde_json::json!({
            "enabled": self.enabled,
            "connected": self.connected,
            "connecting": self.connecting,
            "passwordFor": self.password_for,
            "error": self.error,
            "scanned": self.scanned,
            "saved": saved,
            "nets": nets,
        })
        .to_string()
    }

    pub fn apply_status(&mut self, status: &WifiStatus) -> bool {
        self.enabled = status.enabled;
        self.connected = status.connected;
        if !status.enabled {
            self.networks.clear();
            self.saved.clear();
            if self.scan_spun {
                self.scan_spun = false;
                return true;
            }
        }
        false
    }

    pub fn apply_scan(&mut self, networks: Vec<WifiNetwork>) {
        self.networks = networks;
        self.scanned = true;
        if let Some(ssid) = &self.password_for
            && !self.networks.iter().any(|network| &network.ssid == ssid)
        {
            self.password_for = None;
        }
    }

    pub fn apply_saved(&mut self, saved: Vec<String>) {
        self.saved = saved;
    }

    /// Build the rows from state. The error row comes first so it remains
    /// visible inside the menu's row cap.
    pub fn build_rows(&self, config: &WifiConfig) -> Vec<WifiMenuRow> {
        let mut rows = Vec::new();
        if let Some(error) = &self.error {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: error.clone(),
                    danger: true,
                },
            });
        }
        if !self.enabled {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "WiFi is off".to_string(),
                    danger: false,
                },
            });
            return rows;
        }
        let current = self.networks.iter().find(|network| network.in_use);
        if self.connected
            && let Some(network) = current
        {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Network {
                    ssid: network.ssid.clone(),
                    emoji: Some(self.connected_glyph(network.signal, &config.icons)),
                    connecting: false,
                    lock: false,
                    check: true,
                    saved: self.saved.contains(&network.ssid),
                    forget: true,
                    active: true,
                    signal: network.signal,
                },
            });
        }
        let listed: Vec<&WifiNetwork> = self
            .networks
            .iter()
            .filter(|network| !network.in_use)
            .collect();
        if listed.is_empty() && !self.connected {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: if self.scanned {
                        "No networks found".to_string()
                    } else {
                        "Scanning…".to_string()
                    },
                    danger: false,
                },
            });
        }
        for network in listed {
            let connecting = self.connecting.as_deref() == Some(network.ssid.as_str());
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Network {
                    ssid: network.ssid.clone(),
                    emoji: if connecting {
                        None
                    } else {
                        Some(self.signal_glyph(network.signal, &config.icons))
                    },
                    connecting,
                    lock: !network.security.is_empty(),
                    check: false,
                    saved: self.saved.contains(&network.ssid),
                    forget: self.saved.contains(&network.ssid),
                    active: false,
                    signal: network.signal,
                },
            });
            if self.password_for.as_deref() == Some(network.ssid.as_str()) {
                rows.push(WifiMenuRow {
                    kind: WifiMenuRowKind::PasswordEntry {
                        ssid: network.ssid.clone(),
                        placeholder: format!("Password for {}", network.ssid),
                        value: self.password_text.clone(),
                    },
                });
            }
        }
        rows
    }

    /// Prime the menu before it maps: the status and active SSID read first so
    /// the window starts at the current-network row.
    pub fn prime(
        &mut self,
        status: Option<&WifiStatus>,
        ssid: Option<&str>,
        config: &WifiConfig,
    ) -> Vec<WifiMenuRow> {
        let status = match status {
            Some(status) => WifiStatus {
                enabled: status.enabled,
                connected: status.connected,
                signal: status.signal,
                connectivity: status.connectivity.clone(),
            },
            None => WifiStatus {
                enabled: true,
                connected: false,
                signal: 0,
                connectivity: "unknown".to_string(),
            },
        };
        if !status.enabled {
            self.enabled = false;
            self.scan_spun = false;
            return vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "WiFi is off".to_string(),
                    danger: false,
                },
            }];
        }
        self.enabled = true;
        self.connected = status.connected;
        if status.connected
            && let Some(ssid) = ssid
        {
            self.networks = vec![WifiNetwork {
                ssid: ssid.to_string(),
                signal: status.signal,
                security: String::new(),
                in_use: true,
            }];
            self.scan_spun = true;
            return self.build_rows(config);
        }
        self.scan_spun = true;
        vec![WifiMenuRow {
            kind: WifiMenuRowKind::Info {
                text: "Scanning…".to_string(),
                danger: false,
            },
        }]
    }

    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    pub fn set_password_text(&mut self, text: String) {
        self.password_text = text;
    }

    /// Click one network row. Returns the backend action to run.
    pub fn click_network(&mut self, ssid: &str, security: &str) -> Option<WifiMenuAction> {
        if self.connecting.is_some() {
            return None;
        }
        if self.password_for.as_deref() == Some(ssid) {
            self.password_for = None;
            self.password_text.clear();
            return Some(WifiMenuAction::Render);
        }
        self.connecting = Some(ssid.to_string());
        self.password_for = None;
        self.password_text.clear();
        self.error = None;
        let _ = security;
        Some(WifiMenuAction::Connect {
            ssid: ssid.to_string(),
            password: None,
        })
    }

    /// Submit the password entry for the named network.
    pub fn submit_password(&mut self, ssid: &str, password: String) -> Option<WifiMenuAction> {
        if self.connecting.is_some() {
            return None;
        }
        self.connecting = Some(ssid.to_string());
        self.password_for = None;
        self.password_text.clear();
        self.error = None;
        Some(WifiMenuAction::Connect {
            ssid: ssid.to_string(),
            password: Some(password),
        })
    }

    pub fn cancel_password(&mut self) {
        self.password_for = None;
        self.password_text.clear();
    }

    /// Complete a connect attempt. Returns a refresh delay in milliseconds on
    /// success, or `None` after showing the password entry or error row.
    pub fn complete_connect(
        &mut self,
        ssid: &str,
        security: &str,
        password_used: bool,
        result: WifiActionResult,
    ) -> Option<u64> {
        self.connecting = None;
        if result.ok {
            return Some(CONNECT_RETRY_DELAY_MS);
        }
        if !password_used && !security.is_empty() {
            self.password_for = Some(ssid.to_string());
        } else {
            self.error = Some(result.error.unwrap_or_else(|| "Connection failed".into()));
        }
        None
    }

    /// Start disconnecting the active network.
    pub fn begin_disconnect(&mut self, ssid: &str) -> bool {
        if self.connecting.is_some() {
            return false;
        }
        self.connecting = Some(ssid.to_string());
        self.error = None;
        true
    }

    pub fn complete_disconnect(&mut self, result: WifiActionResult) -> u64 {
        self.connecting = None;
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Disconnect failed".into()));
        }
        DISCONNECT_REFRESH_DELAY_MS
    }

    /// Start forgetting a saved profile. Returns false while another action
    /// is in flight.
    pub fn begin_forget(&mut self, ssid: &str) -> bool {
        if self.connecting.is_some() {
            return false;
        }
        let _ = ssid;
        true
    }

    pub fn complete_forget(&mut self, result: WifiActionResult) -> u64 {
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Forget failed".into()));
        }
        FORGET_REFRESH_DELAY_MS
    }

    /// Clear a stuck connect state after the action watchdog expires.
    pub fn action_watchdog_expired(&mut self) -> bool {
        if self.connecting.is_some() {
            self.connecting = None;
            true
        } else {
            false
        }
    }

    /// Close the menu. Returns true when the applet scan spin must stop.
    pub fn close(&mut self) -> bool {
        if self.scan_spun {
            self.scan_spun = false;
            true
        } else {
            false
        }
    }
}
