use super::*;

pub(super) enum BluetoothInner {
    Inline(BluetoothState),
    Background(BackgroundBluetooth),
}

#[derive(Default)]
pub struct BluetoothDomain {
    pub(super) inner: Option<BluetoothInner>,
    pub(super) events: Option<crate::domains::events::DbusWatch>,
    pub(super) wake: Option<crate::domains::events::WakeFlag>,
    pub(super) rate: Option<BluetoothRateSampler>,
}

#[allow(non_upper_case_globals)]
pub const BluetoothDomain: BluetoothDomain = BluetoothDomain {
    inner: None,
    events: None,
    wake: None,
    rate: None,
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
            rate: None,
        }
    }

    pub fn with_provider_and_rate(
        provider: Box<dyn BluetoothProvider>,
        rate_provider: Box<dyn BluetoothRateProvider>,
        store_path: PathBuf,
    ) -> Self {
        Self {
            inner: Some(BluetoothInner::Inline(BluetoothState {
                provider,
                store: store_at(store_path),
                agent_registered: false,
            })),
            events: None,
            wake: None,
            rate: Some(BluetoothRateSampler::new(rate_provider)),
        }
    }

    pub fn with_rate_provider(rate_provider: Box<dyn BluetoothRateProvider>) -> Self {
        Self {
            inner: None,
            events: None,
            wake: None,
            rate: Some(BluetoothRateSampler::new(rate_provider)),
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
            rate: None,
        }
    }

    pub(super) fn rate_mut(&mut self) -> &mut BluetoothRateSampler {
        self.rate
            .get_or_insert_with(|| BluetoothRateSampler::new(Box::new(HciRateProvider::new())))
    }

    pub(super) fn inline(&mut self) -> Option<&mut BluetoothState> {
        match &mut self.inner {
            Some(BluetoothInner::Inline(state)) => Some(state),
            _ => None,
        }
    }

    pub(super) fn background(&mut self) -> &mut BackgroundBluetooth {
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

    pub(super) fn store_mut(&mut self) -> &mut StateStore {
        if self.inline().is_some() {
            return &mut self.inline().unwrap().store;
        }
        &mut self.background().store
    }

    pub(super) fn dump_store(&mut self) -> String {
        if self.inline().is_some() {
            return dump_store(&self.inline().unwrap().store);
        }
        dump_store(&self.background().store)
    }
}

pub(super) fn to_value<T: Serialize>(value: T, member: &str) -> Result<Value, AppletError> {
    serde_json::to_value(value).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("bluetooth {member}: {error}"),
    })
}

pub(super) fn action_result_value(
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

pub(super) fn string_arg(args: &[Value], index: usize, name: &str) -> Result<String, AppletError> {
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

    fn attach_wake(&mut self, wake: crate::domains::events::WakeFlag) {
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
            "bluetoothRate",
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
            self.events = crate::domains::events::spawn_dbus_watch(
                "org.bluez",
                "subscribeBluetoothStatus",
                self.wake.clone(),
            );
        }
        let mut events = self
            .events
            .as_ref()
            .map(crate::domains::events::DbusWatch::drain)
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
            "bluetoothEnabledStore.path"
            | "bluetoothEnabledStore.get"
            | "bluetoothEnabledStore.ready"
            | "bluetoothEnabledStore.set"
            | "bluetoothEnabledStore.reload"
            | "bluetoothEnabledStore.dump" => self.store_member(member, args),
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
            "bluetoothRate" => {
                let scale = match args.first() {
                    Some(value) if !value.is_null() => NetScale::from_value(value)?,
                    _ => NetScale::default(),
                };
                let state = self.rate_mut().poll(scale);
                to_value(state, member)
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
            "connectDevice" | "disconnectDevice" | "removeDevice" | "pairDevice" => {
                self.device_member(member, args)
            }
            "registerAgent" | "unregisterAgent" => self.agent_member(member),
            other => unknown("bluetooth", other),
        }
    }
}

impl BluetoothDomain {
    fn device_member(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        let path = string_arg(args, 0, "path")?;
        if let Some(state) = self.inline() {
            let result = match member {
                "connectDevice" => state.provider.connect_device(&path),
                "disconnectDevice" => state.provider.disconnect_device(&path),
                "removeDevice" => state.provider.remove_device(&path),
                _ => state.provider.pair_device(&path),
            };
            return to_value(result, member);
        }
        let (action, job) = match member {
            "connectDevice" => ("connectDevice", BtJob::Connect(path)),
            "disconnectDevice" => ("disconnectDevice", BtJob::Disconnect(path)),
            "removeDevice" => ("removeDevice", BtJob::Remove(path)),
            _ => ("pairDevice", BtJob::Pair(path)),
        };
        self.background().queue(action, job);
        Ok(json!({"ok": true, "pending": true, "action": action}))
    }
}

impl BluetoothDomain {
    pub(super) fn store_member(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Result<Value, AppletError> {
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
            _ => unknown("bluetooth", member),
        }
    }

    pub(super) fn agent_member(&mut self, member: &str) -> Result<Value, AppletError> {
        match member {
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
            _ => unknown("bluetooth", member),
        }
    }
}
