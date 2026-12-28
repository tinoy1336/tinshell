//! Greeter strip domains, logind power actions and session socket client.
use super::*;

/// Power applet step to the logind action name.
pub fn power_action_for_step(step: usize) -> &'static str {
    match step {
        0 => "sleep",
        1 => "hibernate",
        2 => "reboot",
        _ => "shutdown",
    }
}

/// logind Manager method for a greeter power action. Session actions such as
/// lock and logout return none because the greeter has no session to end.
pub fn logind_method(action: &str) -> Option<&'static str> {
    match action {
        "sleep" => Some("Suspend"),
        "hibernate" => Some("Hibernate"),
        "reboot" => Some("Reboot"),
        "shutdown" => Some("PowerOff"),
        _ => None,
    }
}

/// busctl argument vector for one power action.
pub fn logind_call(action: &str) -> Option<LogindCall> {
    let method = logind_method(action)?;
    Some(LogindCall {
        method: method.to_string(),
        argv: vec![
            "--system".into(),
            "call".into(),
            LOGIND_DEST.into(),
            LOGIND_PATH.into(),
            LOGIND_IFACE.into(),
            method.into(),
            "b".into(),
            "true".into(),
        ],
    })
}

/// Run one power action through an injected runner.
pub fn execute_power_action_with(
    action: &str,
    runner: &mut dyn FnMut(&LogindCall) -> bool,
) -> bool {
    let Some(call) = logind_call(action) else {
        return false;
    };
    runner(&call)
}

/// Run one power action with busctl, bounded so a stuck bus cannot hang the
/// screen.
pub fn execute_power_action(action: &str) -> bool {
    let Some(call) = logind_call(action) else {
        return false;
    };
    let args: Vec<&str> = call.argv.iter().map(String::as_str).collect();
    match run_bounded("busctl", &args, LOGIND_TIMEOUT_MS) {
        Ok(output) => output.success,
        Err(_) => false,
    }
}

/// Volume cell policy: the lock mode reads the live sink; before login there
/// is no session audio and the cell reports no sink.
pub fn volume_available(is_lock: bool) -> bool {
    is_lock
}

/// Paths the greeter strip reads for live hardware readings.
#[derive(Debug, Clone)]
pub struct StripPaths {
    pub battery_capacity: PathBuf,
    pub battery_charge_threshold: PathBuf,
    pub backlight_dir: PathBuf,
    pub proc_stat: PathBuf,
    pub proc_meminfo: PathBuf,
}

impl Default for StripPaths {
    fn default() -> Self {
        Self {
            battery_capacity: PathBuf::from("/sys/class/power_supply/BAT0/capacity"),
            battery_charge_threshold: PathBuf::from(
                "/sys/class/power_supply/BAT0/charge_control_end_threshold",
            ),
            backlight_dir: PathBuf::from("/sys/class/backlight"),
            proc_stat: PathBuf::from("/proc/stat"),
            proc_meminfo: PathBuf::from("/proc/meminfo"),
        }
    }
}

/// True when the battery capacity source has a numeric reading.
pub fn battery_capacity_readable(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| raw.trim().parse::<i32>().is_ok())
}

/// True when any backlight device exposes a brightness level.
pub fn brightness_level_readable(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        std::fs::read_to_string(entry.path().join(APPLET_BRIGHTNESS))
            .map(|raw| !raw.trim().is_empty())
            .unwrap_or(false)
    })
}

/// True when the CPU and memory counter sources are readable.
pub fn performance_counters_readable(stat: &Path, meminfo: &Path) -> bool {
    let stat_ok = std::fs::read_to_string(stat)
        .map(|text| text.contains("cpu "))
        .unwrap_or(false);
    let mem_ok = std::fs::read_to_string(meminfo)
        .map(|text| !text.trim().is_empty())
        .unwrap_or(false);
    stat_ok && mem_ok
}

struct GreeterFsDomain {
    inner: FsDomain,
}

impl Domain for GreeterFsDomain {
    fn name(&self) -> &'static str {
        "fs"
    }

    fn members(&self) -> &'static [&'static str] {
        self.inner.members()
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "readUserFileAsync" => Ok(serde_json::json!({"ok": false, "contents": ""})),
            "writeUserFileAsync" => Ok(Value::Bool(false)),
            other => self.inner.call(other, args),
        }
    }
}

struct GreeterVolumeDomain {
    inner: VolumeDomain,
    allow_sink: bool,
}

impl Domain for GreeterVolumeDomain {
    fn name(&self) -> &'static str {
        APPLET_VOLUME
    }

    fn members(&self) -> &'static [&'static str] {
        self.inner.members()
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if member == "volumeState" && !self.allow_sink {
            return Ok(no_sink_state().to_json());
        }
        if member == "sinkReady" && !self.allow_sink {
            return Ok(Value::Bool(false));
        }
        if matches!(member, "setVolume" | "setMuted") && !self.allow_sink {
            return Ok(Value::Null);
        }
        match member {
            "volumeState" | "sinkReady" | "setVolume" | "setMuted" => self.inner.call(member, args),
            other => unknown(APPLET_VOLUME, other),
        }
    }
}

/// Build the in-process backend with the greeter's local domains. Before
/// login the volume domain answers no sink.
pub fn local_backend(is_lock: bool) -> Backend {
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(BatteryDomain));
    backend.register_domain(Box::new(BrightnessDomain));
    backend.register_domain(Box::new(CpuDomain::default()));
    backend.register_domain(Box::new(SystemDomain));
    backend.register_domain(Box::new(PowerProfileDomain));
    backend.register_domain(Box::new(TlpDomain::default()));
    backend.register_domain(Box::new(PowerSupplyEventsDomain));
    backend.register_domain(Box::new(GreeterVolumeDomain {
        inner: VolumeDomain,
        allow_sink: volume_available(is_lock),
    }));
    backend.register_domain(Box::new(GreeterFsDomain { inner: FsDomain }));
    backend
}

/// Error from one applets socket request.
#[derive(Debug, thiserror::Error)]
pub enum StripSocketError {
    #[error("applets socket io failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("applets socket frame failed: {0}")]
    Frame(String),
    #[error("applets socket answered {0}")]
    Protocol(String),
}

/// Client that sends one Hello and one Request over the applets socket.
pub struct SessionSocketClient {
    path: PathBuf,
    timeout: Duration,
    next_id: u64,
}

impl SessionSocketClient {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            timeout: Duration::from_secs(2),
            next_id: 0,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn id(&mut self) -> String {
        self.next_id += 1;
        self.next_id.to_string()
    }

    /// Call one domain member over the applets socket.
    pub fn request(
        &mut self,
        domain: &str,
        member: &str,
        args: &[Value],
    ) -> Result<AppletEnvelope, StripSocketError> {
        let mut stream = UnixStream::connect(&self.path)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let mut reader = stream.try_clone()?;
        let hello_id = self.id();
        let hello = ClientFrame::Hello {
            id: hello_id,
            proto: APPLETS_SOCKET_PROTO,
        };
        write_frame(&mut stream, &hello, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        let hello_reply: ServerFrame = read_frame(&mut reader, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        match hello_reply {
            ServerFrame::Hello { proto, .. } if proto == APPLETS_SOCKET_PROTO => {}
            ServerFrame::Hello { proto, .. } => {
                return Err(StripSocketError::Protocol(format!(
                    "unsupported applets protocol {proto}"
                )));
            }
            ServerFrame::Reply { .. } => {
                return Err(StripSocketError::Protocol(
                    "expected hello reply".to_string(),
                ));
            }
        }
        let request_id = self.id();
        let request = ClientFrame::Request {
            id: request_id.clone(),
            domain: domain.to_string(),
            member: member.to_string(),
            args: args.to_vec(),
        };
        write_frame(&mut stream, &request, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        let reply: ServerFrame = read_frame(&mut reader, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        match reply {
            ServerFrame::Reply { id, envelope } if id == request_id => Ok(envelope),
            ServerFrame::Reply { id, .. } => Err(StripSocketError::Protocol(format!(
                "reply id {id} did not match {request_id}"
            ))),
            ServerFrame::Hello { .. } => Err(StripSocketError::Protocol(
                "expected request reply".to_string(),
            )),
        }
    }
}

/// Probe for the session media state through the applets socket.
pub fn probe_session_media(
    client: &mut SessionSocketClient,
) -> Result<AppletEnvelope, StripSocketError> {
    client.request("mpris", "mprisState", &[])
}
