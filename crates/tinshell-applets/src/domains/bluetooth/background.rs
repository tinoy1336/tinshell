use super::*;

pub(super) enum BtJob {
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

pub(super) enum BtDone {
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

pub(super) struct BtJobResult {
    pub(super) op: &'static str,
    pub(super) done: BtDone,
}

pub(super) struct BackgroundBluetooth {
    pub(super) sender: Sender<BtJob>,
    pub(super) receiver: Receiver<BtJobResult>,
    pub(super) pending: BTreeSet<&'static str>,
    pub(super) status: BluetoothStatus,
    pub(super) devices: Vec<BluetoothDevice>,
    pub(super) discovering: bool,
    pub(super) adapter_exists: bool,
    pub(super) store: StateStore,
    pub(super) agent: Option<BlueZAgent>,
    pub(super) agent_registered: bool,
    pub(super) wake: Option<crate::domains::events::WakeFlag>,
}

pub(super) fn agent_live() -> bool {
    !cfg!(test) && std::env::var("TINSHELL_DEV").ok().as_deref() != Some("1")
}

impl BackgroundBluetooth {
    pub(super) fn new(
        provider: Box<dyn BluetoothProvider>,
        store: StateStore,
        wake: Option<crate::domains::events::WakeFlag>,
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
                        wake.signal();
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

    pub(super) fn queue(&mut self, op: &'static str, job: BtJob) {
        if op == "setEnabled" || self.pending.insert(op) {
            let _ = self.sender.send(job);
        }
    }

    pub(super) fn refresh(&mut self) {
        self.queue("status", BtJob::Status);
        self.queue("discovering", BtJob::Discovering);
        self.queue("list", BtJob::List);
    }

    pub(super) fn ensure_agent(&mut self) -> Option<&BlueZAgent> {
        if self.agent.is_none() && agent_live() {
            self.agent = Some(BlueZAgent::spawn_system());
        }
        self.agent.as_ref()
    }
}
