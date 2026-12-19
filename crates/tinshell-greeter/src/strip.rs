//! Greeter applet strip model, local OS domains, session socket client and
//! logind power actions.

use std::collections::BTreeMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tinshell_applets::applet::Applet;
use tinshell_applets::backend::Backend;
use tinshell_applets::domains::battery::BatteryDomain;
use tinshell_applets::domains::brightness::BrightnessDomain;
use tinshell_applets::domains::cpu::CpuDomain;
use tinshell_applets::domains::fs::{FsDomain, run_bounded};
use tinshell_applets::domains::power_profile::PowerProfileDomain;
use tinshell_applets::domains::power_supply_events::PowerSupplyEventsDomain;
use tinshell_applets::domains::system::SystemDomain;
use tinshell_applets::domains::tlp::TlpDomain;
use tinshell_applets::domains::volume::{VolumeDomain, no_sink_state};
use tinshell_applets::domains::{Domain, unknown};
use tinshell_ipc::applets::{
    APPLETS_SOCKET_PROTO, AppletEnvelope, AppletError, ClientFrame, ServerFrame,
};
use tinshell_ipc::{read_frame, write_frame};

use crate::render::StripRenderCell;

/// Domains the greeter binds in process, before any user session exists.
pub const LOCAL_DOMAINS: &[&str] = &[
    "battery",
    "brightness",
    "cpu",
    "system",
    "power-profile",
    "tlp",
    "power-supply-events",
    "volume",
    "fs",
];

/// Domains read from the session applets socket.
pub const SESSION_SOCKET_DOMAINS: &[&str] = &["mpris", "media-window"];

/// Power actions the greeter calls directly on logind.
pub const POWER_ACTIONS: &[&str] = &["sleep", "hibernate", "reboot", "shutdown"];

/// logind D-Bus destination.
pub const LOGIND_DEST: &str = "org.freedesktop.login1";
/// logind D-Bus object path.
pub const LOGIND_PATH: &str = "/org/freedesktop/login1";
/// logind manager interface.
pub const LOGIND_IFACE: &str = "org.freedesktop.login1.Manager";
/// Bound on one logind call.
pub const LOGIND_TIMEOUT_MS: u64 = 10_000;

/// Readings a data cell needs before it may leave the parked state.
pub const DATA_GATED_APPLETS: &[&str] = &["battery", "brightness", "performance", "media"];

/// One applet reading passed into strip rendering.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StripIconSample {
    pub available: bool,
    pub percent: Option<f64>,
    pub muted: bool,
    pub glyph: Option<String>,
}

/// A logind call produced for one power action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogindCall {
    pub method: String,
    pub argv: Vec<String>,
}

/// Strip cells and transport availability.
#[derive(Debug, Clone, PartialEq)]
pub struct StripState {
    pub applets: Vec<String>,
    pub cells: Vec<StripCell>,
    pub transport_up: bool,
    pub samples: BTreeMap<String, StripIconSample>,
}

/// Visibility and gate state for one hosted applet.
#[derive(Debug, Clone, PartialEq)]
pub struct StripCell {
    pub name: String,
    pub row_hidden: bool,
    pub deactivated: bool,
    pub gate: bool,
    pub via_transport: bool,
    pub follows: Option<String>,
    pub visible: bool,
}

impl StripCell {
    pub fn new(name: &str) -> Self {
        let follows = (name == "volume").then(|| "media".to_string());
        let is_power = name == "power";
        let gated = DATA_GATED_APPLETS.contains(&name) || name == "media";
        let via_transport = matches!(name, "media" | "mpris" | "media-window");
        Self {
            name: name.to_string(),
            row_hidden: false,
            deactivated: false,
            gate: is_power || !gated,
            via_transport,
            follows,
            visible: false,
        }
    }
}

impl StripState {
    /// Build cells for the ordered applet list.
    pub fn new(applets: &[String]) -> Self {
        let cells = applets.iter().map(|name| StripCell::new(name)).collect();
        let mut state = Self {
            applets: applets.to_vec(),
            cells,
            transport_up: false,
            samples: BTreeMap::new(),
        };
        state.recompute();
        state
    }

    fn cell(&self, name: &str) -> Option<&StripCell> {
        self.cells.iter().find(|cell| cell.name == name)
    }

    fn cell_mut(&mut self, name: &str) -> Option<&mut StripCell> {
        self.cells.iter_mut().find(|cell| cell.name == name)
    }

    /// Recompute every derived cell visibility.
    pub fn recompute(&mut self) {
        let names: Vec<String> = self.cells.iter().map(|cell| cell.name.clone()).collect();
        for name in &names {
            let Some(cell) = self.cell(name) else {
                continue;
            };
            let visible = match &cell.follows {
                Some(source) => self.cell(source).is_some_and(|cell| cell.visible),
                None => {
                    !cell.row_hidden
                        && !cell.deactivated
                        && cell.gate
                        && (!cell.via_transport || self.transport_up)
                }
            };
            if let Some(cell) = self.cell_mut(name) {
                cell.visible = visible;
            }
        }
    }

    /// Store one sample and open that cell's gate when data is real.
    pub fn set_sample(&mut self, name: &str, sample: StripIconSample) {
        let usable = sample.available;
        self.samples.insert(name.to_string(), sample);
        let transport_up = self.transport_up;
        if let Some(cell) = self.cell_mut(name) {
            let transport_ok = !cell.via_transport || transport_up;
            cell.gate = usable && transport_ok;
        }
        self.recompute();
    }

    /// Mark a first-sample probe as answered without storing a value.
    pub fn set_sample_ready(&mut self, name: &str, ready: bool) {
        let transport_up = self.transport_up;
        if let Some(cell) = self.cell_mut(name) {
            let transport_ok = !cell.via_transport || transport_up;
            cell.gate = ready && transport_ok;
        }
        self.recompute();
    }

    /// Session applets socket availability changed.
    pub fn set_transport(&mut self, up: bool) {
        self.transport_up = up;
        for cell in &mut self.cells {
            if cell.via_transport {
                cell.gate = cell.gate && up;
            }
        }
        self.recompute();
    }

    /// Park or reveal one cell through dock row policy. The power cell is
    /// never parked because its logind actions have no session dependency.
    pub fn set_row_hidden(&mut self, name: &str, hidden: bool) {
        if let Some(cell) = self.cell_mut(name) {
            cell.row_hidden = if name == "power" { false } else { hidden };
        }
        self.recompute();
    }

    /// Deactivate one cell; the media applet uses this when no player exists.
    pub fn set_deactivated(&mut self, name: &str, deactivated: bool) {
        if let Some(cell) = self.cell_mut(name) {
            cell.deactivated = deactivated;
        }
        self.recompute();
    }

    /// Visible applet names in configured order.
    pub fn visible_names(&self) -> Vec<String> {
        self.cells
            .iter()
            .filter(|cell| cell.visible)
            .map(|cell| cell.name.clone())
            .collect()
    }

    /// Render cells for the strip painter.
    pub fn render_cells(&self) -> Vec<StripRenderCell> {
        self.cells
            .iter()
            .map(|cell| StripRenderCell {
                name: cell.name.clone(),
                sample: self.samples.get(&cell.name).cloned().unwrap_or_default(),
                visible: cell.visible,
            })
            .collect()
    }
}

/// Greeter strip configuration and hosted applets.
pub struct StripHost {
    pub applets: Vec<Box<dyn Applet>>,
    pub margin_bottom: f64,
    pub state: StripState,
}

impl StripHost {
    pub fn new(margin_bottom: f64) -> Self {
        Self {
            applets: Vec::new(),
            margin_bottom,
            state: StripState::new(&[]),
        }
    }

    /// Build a host from the configured applet names and side margin.
    pub fn with_applets(applets: &[String], margin_bottom: f64) -> Self {
        let mounted = applets
            .iter()
            .filter_map(|name| tinshell_applets::from_key(name))
            .collect();
        Self {
            applets: mounted,
            margin_bottom,
            state: StripState::new(applets),
        }
    }

    /// True when the greeter answers this domain in process.
    pub fn is_local_domain(domain: &str) -> bool {
        LOCAL_DOMAINS.contains(&domain)
    }

    /// True when the domain travels over the session applets socket.
    pub fn is_session_domain(domain: &str) -> bool {
        SESSION_SOCKET_DOMAINS.contains(&domain)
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
        std::fs::read_to_string(entry.path().join("brightness"))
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
        "volume"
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
            other => unknown("volume", other),
        }
    }
}

/// Build the in-process backend with the greeter's local domains. Before
/// login the volume domain answers no sink.
pub fn local_backend(is_lock: bool) -> Backend {
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(BatteryDomain));
    backend.register_domain(Box::new(BrightnessDomain));
    backend.register_domain(Box::new(CpuDomain));
    backend.register_domain(Box::new(SystemDomain));
    backend.register_domain(Box::new(PowerProfileDomain));
    backend.register_domain(Box::new(TlpDomain));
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

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    use serde_json::json;

    use super::*;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-greeter-strip-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn local_and_session_domains_are_split() {
        for domain in LOCAL_DOMAINS {
            assert!(StripHost::is_local_domain(domain), "{domain}");
            assert!(!StripHost::is_session_domain(domain), "{domain}");
        }
        for domain in SESSION_SOCKET_DOMAINS {
            assert!(StripHost::is_session_domain(domain), "{domain}");
            assert!(!StripHost::is_local_domain(domain), "{domain}");
        }
        assert!(StripHost::is_local_domain("battery"));
        assert!(StripHost::is_local_domain("volume"));
        assert!(StripHost::is_local_domain("power-supply-events"));
        assert!(StripHost::is_session_domain("mpris"));
        assert!(StripHost::is_session_domain("media-window"));
    }

    #[test]
    fn power_actions_map_to_logind_methods() {
        assert_eq!(logind_method("sleep"), Some("Suspend"));
        assert_eq!(logind_method("hibernate"), Some("Hibernate"));
        assert_eq!(logind_method("reboot"), Some("Reboot"));
        assert_eq!(logind_method("shutdown"), Some("PowerOff"));
        assert_eq!(logind_method("lock"), None);
        assert_eq!(logind_method("logout"), None);
        assert!(!volume_available(false));
        assert!(volume_available(true));
        let host = StripHost::new(8.0);
        assert_eq!(host.margin_bottom, 8.0);
        assert!(host.applets.is_empty());
    }

    #[test]
    fn power_action_builds_busctl_call_and_handles_unknown_actions() {
        let call = logind_call("reboot").unwrap();
        assert_eq!(call.method, "Reboot");
        assert_eq!(
            call.argv,
            vec![
                "--system",
                "call",
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "Reboot",
                "b",
                "true",
            ]
        );
        let mut seen = None;
        let ok = execute_power_action_with("shutdown", &mut |call| {
            seen = Some(call.method.clone());
            true
        });
        assert!(ok);
        assert_eq!(seen.as_deref(), Some("PowerOff"));
        let mut called = false;
        assert!(!execute_power_action_with("lock", &mut |_| {
            called = true;
            true
        }));
        assert!(!called);
    }

    #[test]
    fn local_sample_sources_gate_unavailable_hardware() {
        let dir = scratch_dir();
        let capacity = dir.join("capacity");
        assert!(!battery_capacity_readable(&capacity));
        std::fs::write(&capacity, "72\n").unwrap();
        assert!(battery_capacity_readable(&capacity));
        std::fs::write(&capacity, "").unwrap();
        assert!(!battery_capacity_readable(&capacity));
        let backlight = dir.join("backlight");
        assert!(!brightness_level_readable(&backlight));
        std::fs::create_dir_all(backlight.join("intel_backlight")).unwrap();
        std::fs::write(backlight.join("intel_backlight/brightness"), "50\n").unwrap();
        assert!(brightness_level_readable(&backlight));
        let stat = dir.join("stat");
        let meminfo = dir.join("meminfo");
        assert!(!performance_counters_readable(&stat, &meminfo));
        std::fs::write(&stat, "cpu  1 2 3\n").unwrap();
        std::fs::write(&meminfo, "MemTotal: 1 kB\n").unwrap();
        assert!(performance_counters_readable(&stat, &meminfo));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn local_backend_binds_required_domains_and_refuses_home_files() {
        let mut backend = local_backend(false);
        for name in [
            "battery",
            "brightness",
            "cpu",
            "system",
            "power-profile",
            "tlp",
            "power-supply-events",
            "volume",
            "fs",
        ] {
            assert!(backend.has_domain(name), "missing {name}");
        }
        let envelope = backend.call("fs", "readUserFileAsync", &[json!("/etc/passwd")]);
        match envelope {
            AppletEnvelope::Ok(value) => {
                assert_eq!(value, json!({"ok": false, "contents": ""}));
            }
            other => panic!("expected refusal, got {other:?}"),
        }
        let envelope = backend.call(
            "fs",
            "writeUserFileAsync",
            &[json!("/tmp/x"), json!("data")],
        );
        match envelope {
            AppletEnvelope::Ok(value) => assert_eq!(value, json!(false)),
            other => panic!("expected refusal, got {other:?}"),
        }
        let envelope = backend.call("volume", "sinkReady", &[json!({"id": 1, "channels": [1]})]);
        match envelope {
            AppletEnvelope::Ok(value) => assert_eq!(value, json!(false)),
            other => panic!("expected no-sink answer, got {other:?}"),
        }
    }

    #[test]
    fn volume_reports_no_sink_before_login_and_lock_flag_keeps_the_domain() {
        let mut login = local_backend(false);
        let envelope = login.call("volume", "volumeState", &[]);
        match envelope {
            AppletEnvelope::Ok(value) => {
                assert_eq!(value["available"], json!(false));
                assert_eq!(value["volume"], json!(0));
            }
            other => panic!("expected no-sink reading, got {other:?}"),
        }
        let envelope = login.call("volume", "setVolume", &[json!(50)]);
        assert!(matches!(envelope, AppletEnvelope::Ok(Value::Null)));
        let lock = local_backend(true);
        assert!(lock.has_domain("volume"));
    }

    #[test]
    fn strip_cells_gate_on_samples_follow_media_and_keep_power() {
        let applets: Vec<String> = [
            "battery",
            "performance",
            "media",
            "volume",
            "brightness",
            "power",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let mut state = StripState::new(&applets);
        assert_eq!(state.visible_names(), vec!["power".to_string()]);
        state.set_sample_ready("battery", true);
        state.set_sample_ready("brightness", true);
        state.set_sample_ready("performance", true);
        assert_eq!(
            state.visible_names(),
            vec![
                "battery".to_string(),
                "performance".to_string(),
                "brightness".to_string(),
                "power".to_string()
            ]
        );
        assert!(!state.visible_names().contains(&"volume".to_string()));
        state.set_transport(true);
        state.set_sample(
            "media",
            StripIconSample {
                available: true,
                percent: None,
                muted: false,
                glyph: Some("play".into()),
            },
        );
        let visible = state.visible_names();
        assert!(visible.contains(&"media".to_string()));
        assert!(visible.contains(&"volume".to_string()));
        state.set_row_hidden("power", true);
        assert!(state.visible_names().contains(&"power".to_string()));
        state.set_transport(false);
        let visible = state.visible_names();
        assert!(!visible.contains(&"media".to_string()));
        assert!(!visible.contains(&"volume".to_string()));
        assert!(visible.contains(&"power".to_string()));
        let cells = state.render_cells();
        assert_eq!(cells.len(), applets.len());
        assert!(
            cells
                .iter()
                .any(|cell| cell.name == "media" && !cell.visible)
        );
    }

    #[test]
    fn session_socket_client_exchanges_hello_request_and_reply() {
        let dir = scratch_dir();
        let socket = dir.join("applets.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let hello =
                read_frame::<_, ClientFrame>(&mut stream, tinshell_ipc::MAX_FRAME_BYTES).unwrap();
            match hello {
                ClientFrame::Hello { id, proto } => {
                    assert_eq!(proto, APPLETS_SOCKET_PROTO);
                    write_frame(
                        &mut stream,
                        &ServerFrame::Hello {
                            id,
                            proto: APPLETS_SOCKET_PROTO,
                            pid: 1,
                            user: "greeter".into(),
                            build: None,
                        },
                        tinshell_ipc::MAX_FRAME_BYTES,
                    )
                    .unwrap();
                }
                other => panic!("expected hello, got {other:?}"),
            }
            let request =
                read_frame::<_, ClientFrame>(&mut stream, tinshell_ipc::MAX_FRAME_BYTES).unwrap();
            match request {
                ClientFrame::Request {
                    id, domain, member, ..
                } => {
                    assert_eq!(domain, "mpris");
                    assert_eq!(member, "mprisState");
                    write_frame(
                        &mut stream,
                        &ServerFrame::Reply {
                            id,
                            envelope: AppletEnvelope::ok(json!({"player": "mpv"})),
                        },
                        tinshell_ipc::MAX_FRAME_BYTES,
                    )
                    .unwrap();
                }
                other => panic!("expected request, got {other:?}"),
            }
        });
        let mut client = SessionSocketClient::new(&socket).with_timeout(Duration::from_secs(3));
        let envelope = probe_session_media(&mut client).unwrap();
        assert_eq!(envelope, AppletEnvelope::ok(json!({"player": "mpv"})));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_socket_client_reports_missing_socket() {
        let dir = scratch_dir();
        let mut client = SessionSocketClient::new(dir.join("missing.sock"));
        assert!(matches!(
            probe_session_media(&mut client),
            Err(StripSocketError::Io(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
