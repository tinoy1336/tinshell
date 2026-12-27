use super::*;

pub(super) enum WifiInner {
    Inline(Box<dyn WifiProvider>),
    Background(BackgroundWifi),
}

#[derive(Default)]
pub struct WifiDomain {
    pub(super) inner: Option<WifiInner>,
    pub(super) events: Option<crate::domains::events::DbusWatch>,
    pub(super) refresh_probe: bool,
    pub(super) wake: Option<crate::domains::events::WakeFlag>,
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

    pub(super) fn inline(&mut self) -> Option<&mut Box<dyn WifiProvider>> {
        match &mut self.inner {
            Some(WifiInner::Inline(provider)) => Some(provider),
            _ => None,
        }
    }

    pub(super) fn background(&mut self) -> &mut BackgroundWifi {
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

pub(super) fn string_arg(args: &[Value], index: usize, name: &str) -> Result<String, AppletError> {
    args.get(index)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AppletError {
            kind: AppletErrorKind::BadArg,
            message: format!("{name} must be a string"),
        })
}

pub(super) fn to_value<T: Serialize>(value: T, member: &str) -> Result<Value, AppletError> {
    serde_json::to_value(value).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("wifi {member}: {error}"),
    })
}

pub(super) fn pending_result(member: &str) -> Value {
    serde_json::json!({"ok": true, "pending": true, "action": member})
}

impl Domain for WifiDomain {
    fn name(&self) -> &'static str {
        "wifi"
    }

    fn attach_wake(&mut self, wake: crate::domains::events::WakeFlag) {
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
            self.events = crate::domains::events::spawn_dbus_watch(
                "org.freedesktop.NetworkManager",
                "subscribeWifiStatus",
                self.wake.clone(),
            );
        }
        let mut events = self
            .events
            .as_ref()
            .map(crate::domains::events::DbusWatch::drain)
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
            "connectWifi" => self.connect_wifi(args, member),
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

impl WifiDomain {
    fn connect_wifi(&mut self, args: &[Value], member: &str) -> Result<Value, AppletError> {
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
}
