//! Default audio sink level, mute state and device class.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tinshell_ipc::applets::AppletError;

use super::commit::LatestCommit;
use super::fs::run_bounded;
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, bad_arg, unknown};

/// Output device class used for the applet ring colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakerKind {
    Bluetooth,
    Usb,
    Headset,
    Speaker,
}

impl SpeakerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SpeakerKind::Bluetooth => "bluetooth",
            SpeakerKind::Usb => "usb",
            SpeakerKind::Headset => "headset",
            SpeakerKind::Speaker => "speaker",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "bluetooth" => Some(SpeakerKind::Bluetooth),
            "usb" => Some(SpeakerKind::Usb),
            "headset" => Some(SpeakerKind::Headset),
            "speaker" => Some(SpeakerKind::Speaker),
            _ => None,
        }
    }
}

/// Current default sink state.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeState {
    pub available: bool,
    pub volume: f64,
    pub muted: bool,
    pub kind: SpeakerKind,
}

impl VolumeState {
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("available".to_string(), json!(self.available));
        object.insert("volume".to_string(), json!(self.volume.round() as i64));
        object.insert("muted".to_string(), json!(self.muted));
        object.insert("kind".to_string(), json!(self.kind.as_str()));
        Value::Object(object)
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let available = object.get("available")?.as_bool()?;
        let volume = object.get("volume").and_then(Value::as_f64).unwrap_or(0.0);
        let muted = object
            .get("muted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let kind = object
            .get("kind")
            .and_then(Value::as_str)
            .and_then(SpeakerKind::parse)
            .unwrap_or(SpeakerKind::Speaker);
        Some(VolumeState {
            available,
            volume,
            muted,
            kind,
        })
    }
}

/// Placeholder state when there is no readable default sink.
pub fn no_sink_state() -> VolumeState {
    VolumeState {
        available: false,
        volume: 0.0,
        muted: false,
        kind: SpeakerKind::Speaker,
    }
}

/// Whether an endpoint accessor holds a bound sink.
pub fn sink_ready(id: i64, channels: usize) -> bool {
    id > 0 && channels > 0
}

/// Classify a sink from its bus and form factor.
pub fn classify_output(bus: &str, form_factor: &str) -> SpeakerKind {
    if bus == "bluetooth" {
        return SpeakerKind::Bluetooth;
    }
    if bus == "usb" {
        return SpeakerKind::Usb;
    }
    if matches!(form_factor, "headset" | "headphone" | "phone") {
        return SpeakerKind::Headset;
    }
    SpeakerKind::Speaker
}

/// Parse `wpctl get-volume` output into a level and mute flag.
pub fn parse_wpctl_volume(output: &str) -> Option<(f64, bool)> {
    let rest = output.split("Volume:").nth(1)?.trim();
    let token = rest.split_whitespace().next()?;
    let level = token.parse::<f64>().ok()?;
    if !level.is_finite() {
        return None;
    }
    let muted = output.contains("[MUTED]");
    Some((level, muted))
}

fn parse_wpctl_properties(output: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(
            key.trim().trim_start_matches('*').trim().to_string(),
            value.trim().trim_matches('"').to_string(),
        );
    }
    values
}

/// Extract bus and form factor values from `wpctl inspect` output.
pub fn parse_wpctl_inspect(output: &str) -> (String, String) {
    let values = parse_wpctl_properties(output);
    let bus = values.get("device.bus").cloned().unwrap_or_default();
    let form_factor = values
        .get("device.form-factor")
        .or_else(|| values.get("device.form_factor"))
        .or_else(|| values.get("form_factor"))
        .cloned()
        .unwrap_or_default();
    (bus, form_factor)
}

/// Device id carried by a sink node's `wpctl inspect` output.
pub fn parse_wpctl_device_id(output: &str) -> Option<String> {
    parse_wpctl_properties(output)
        .get("device.id")
        .filter(|id| !id.is_empty())
        .cloned()
}

/// Resolve the sink class from a node inspect output and its device output.
fn classify_sink_inspect(
    node_output: &str,
    mut device_output: impl FnMut(&str) -> Option<String>,
) -> SpeakerKind {
    if let Some(id) = parse_wpctl_device_id(node_output)
        && let Some(output) = device_output(&id)
    {
        let (bus, form_factor) = parse_wpctl_inspect(&output);
        if !bus.is_empty() || !form_factor.is_empty() {
            return classify_output(&bus, &form_factor);
        }
    }
    let (bus, form_factor) = parse_wpctl_inspect(node_output);
    classify_output(&bus, &form_factor)
}

fn read_sink() -> VolumeState {
    let Ok(get) = run_bounded("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"], 1000) else {
        return no_sink_state();
    };
    if !get.success {
        return no_sink_state();
    }
    let Some((raw_level, muted)) = parse_wpctl_volume(&get.stdout) else {
        return no_sink_state();
    };
    let node_output = match run_bounded("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"], 1000) {
        Ok(inspect) if inspect.success => inspect.stdout,
        _ => String::new(),
    };
    let kind = classify_sink_inspect(&node_output, |id| {
        match run_bounded("wpctl", &["inspect", id], 1000) {
            Ok(inspect) if inspect.success => Some(inspect.stdout),
            _ => None,
        }
    });
    VolumeState {
        available: true,
        volume: ((raw_level * 100.0).round()).clamp(0.0, 100.0),
        muted,
        kind,
    }
}

fn run_volume_level(pct: f64, state: &VolumeState, mut run: impl FnMut(&[&str])) {
    if !pct.is_finite() || !state.available {
        return;
    }
    let level = pct.clamp(0.0, 100.0);
    let fraction = format!("{:.4}", level / 100.0);
    run(&["set-volume", "@DEFAULT_AUDIO_SINK@", fraction.as_str()]);
    if level > 0.0 && state.muted {
        run(&["set-mute", "@DEFAULT_AUDIO_SINK@", "0"]);
    }
}

/// Operations against the audio server behind the volume domain.
pub trait VolumeProvider: Send {
    fn read(&mut self) -> VolumeState;
    fn set_level(&mut self, pct: f64);
    fn set_muted(&mut self, muted: bool);
}

/// Default provider calling `wpctl`.
pub struct SystemVolumeProvider;

impl VolumeProvider for SystemVolumeProvider {
    fn read(&mut self) -> VolumeState {
        read_sink()
    }

    fn set_level(&mut self, pct: f64) {
        let state = read_sink();
        run_volume_level(pct, &state, |args| {
            let _ = run_bounded("wpctl", args, 1000);
        });
    }

    fn set_muted(&mut self, muted: bool) {
        if !read_sink().available {
            return;
        }
        let value = if muted { "1" } else { "0" };
        let _ = run_bounded("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", value], 1000);
    }
}

/// True for `pactl subscribe` events that can change the default sink level,
/// mute flag or device class.
pub fn volume_event_is_relevant(line: &str) -> bool {
    let line = line.trim();
    if !line.starts_with("Event '") {
        return false;
    }
    let Some((_, rest)) = line.split_once(" on ") else {
        return false;
    };
    matches!(
        rest.split_whitespace().next(),
        Some("sink" | "server" | "card")
    )
}

struct VolumeWrite {
    seq: u64,
    action: VolumeWriteAction,
}

enum VolumeWriteAction {
    Level(f64),
    Muted(bool),
}

struct VolumeStateInner {
    probe: Arc<AsyncProbe<Value>>,
    pending_writes: Arc<AtomicBool>,
    latest_write: Arc<AtomicU64>,
    commit: LatestCommit<VolumeWrite>,
}

impl VolumeStateInner {
    fn new(provider: Box<dyn VolumeProvider>) -> Self {
        let provider: Arc<Mutex<Box<dyn VolumeProvider>>> = Arc::new(Mutex::new(provider));
        let probe_provider = Arc::clone(&provider);
        let probe = Arc::new(AsyncProbe::new("volume-probe", move || {
            let mut provider = probe_provider.lock().unwrap();
            provider.read().to_json()
        }));
        let pending_writes = Arc::new(AtomicBool::new(false));
        let latest_write = Arc::new(AtomicU64::new(0));
        let commit_provider = Arc::clone(&provider);
        let commit_probe = Arc::clone(&probe);
        let commit_pending = Arc::clone(&pending_writes);
        let commit_latest = Arc::clone(&latest_write);
        let commit = LatestCommit::new("volume-commit", move |write: VolumeWrite| {
            {
                let mut provider = commit_provider.lock().unwrap();
                match write.action {
                    VolumeWriteAction::Level(pct) => provider.set_level(pct),
                    VolumeWriteAction::Muted(muted) => provider.set_muted(muted),
                }
            }
            // Discard any probe that started before this write so a stale level
            // cannot be published after the local change.
            commit_probe.request_now();
            if write.seq == commit_latest.load(Ordering::SeqCst) {
                commit_pending.store(false, Ordering::SeqCst);
                if write.seq != commit_latest.load(Ordering::SeqCst) {
                    commit_pending.store(true, Ordering::SeqCst);
                }
            }
        });
        Self {
            probe,
            pending_writes,
            latest_write,
            commit,
        }
    }

    fn submit(&self, action: VolumeWriteAction) {
        let seq = self.latest_write.fetch_add(1, Ordering::SeqCst) + 1;
        self.pending_writes.store(true, Ordering::SeqCst);
        self.commit.submit(VolumeWrite { seq, action });
        self.probe.request_now();
    }
}

#[derive(Default)]
struct VolumeDomainState {
    inner: Option<VolumeStateInner>,
    events: Option<super::events::DbusWatch>,
    wake: Option<super::events::WakeFlag>,
}

impl VolumeDomainState {
    fn state(&mut self) -> &mut VolumeStateInner {
        let wake = self.wake.clone();
        let inner = self
            .inner
            .get_or_insert_with(|| VolumeStateInner::new(Box::new(SystemVolumeProvider)));
        if let Some(wake) = wake {
            inner.probe.set_wake(wake);
        }
        inner
    }
}

/// Readiness tested from a request argument shaped like an endpoint.
pub fn sink_ready_from_value(value: Option<&Value>) -> bool {
    let Some(object) = value.and_then(Value::as_object) else {
        return false;
    };
    let id = object.get("id").and_then(Value::as_f64).unwrap_or(0.0);
    let channels = object
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    sink_ready(id as i64, channels)
}

#[derive(Default)]
pub struct VolumeDomain {
    state: VolumeDomainState,
}

#[allow(non_upper_case_globals)]
pub const VolumeDomain: VolumeDomain = VolumeDomain {
    state: VolumeDomainState {
        inner: None,
        events: None,
        wake: None,
    },
};

impl VolumeDomain {
    /// Build a domain backed by an explicit provider.
    pub fn with_provider(provider: Box<dyn VolumeProvider>) -> Self {
        Self {
            state: VolumeDomainState {
                inner: Some(VolumeStateInner::new(provider)),
                events: None,
                wake: None,
            },
        }
    }
}

impl Domain for VolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn members(&self) -> &'static [&'static str] {
        &["sinkReady", "volumeState", "setVolume", "setMuted"]
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        if self.state.events.is_none() {
            let wake = self.state.wake.clone();
            self.state.events = super::events::spawn_pactl_watch(
                "volumeState",
                |line| volume_event_is_relevant(line).then(|| json!({"event": [true]})),
                wake,
            );
        }
        let changed = !self
            .state
            .events
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default()
            .is_empty();
        let inner = self.state.state();
        let probe = Arc::clone(&inner.probe);
        if changed {
            probe.request_refresh();
        }
        let mut events = Vec::new();
        if !inner.pending_writes.load(Ordering::SeqCst)
            && probe.take_completed()
            && let Some(value) = probe.cached()
        {
            events.push(DomainEvent::new("volumeState", value));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("volume", member);
        }
        match member {
            "sinkReady" => Ok(json!(sink_ready_from_value(args.first()))),
            "volumeState" => {
                if let Some(first) = args.first()
                    && !first.is_null()
                    && first.as_f64().is_none()
                {
                    return Err(bad_arg("poll interval must be a number"));
                }
                Ok(self
                    .state
                    .state()
                    .probe
                    .get(Duration::from_millis(200))
                    .unwrap_or_else(|| no_sink_state().to_json()))
            }
            "setVolume" => {
                if let Some(pct) = args.first().and_then(Value::as_f64) {
                    self.state.state().submit(VolumeWriteAction::Level(pct));
                }
                Ok(Value::Null)
            }
            "setMuted" => {
                if let Some(muted) = args.first().and_then(Value::as_bool) {
                    self.state.state().submit(VolumeWriteAction::Muted(muted));
                }
                Ok(Value::Null)
            }
            _ => unreachable!(),
        }
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.state.wake = Some(wake.clone());
        if let Some(inner) = &mut self.state.inner {
            inner.probe.set_wake(wake);
        }
    }

    fn needs_poll(&self) -> bool {
        false
    }
}

/// Volume domain scoped for a host without the user's audio session, such as
/// the greeter login user. Reads answer no sink and writes report a refused
/// session instead of spawning `wpctl`.
pub struct ScopedVolumeDomain {
    inner: VolumeDomain,
    allow_sink: bool,
}

impl ScopedVolumeDomain {
    pub fn new(allow_sink: bool) -> Self {
        Self {
            inner: VolumeDomain,
            allow_sink,
        }
    }
}

impl Domain for ScopedVolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn members(&self) -> &'static [&'static str] {
        self.inner.members()
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        if self.allow_sink {
            self.inner.attach_wake(wake);
        }
    }

    fn needs_poll(&self) -> bool {
        self.allow_sink && self.inner.needs_poll()
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        if self.allow_sink {
            self.inner.take_events()
        } else {
            Vec::new()
        }
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.allow_sink {
            return match member {
                "volumeState" => Ok(no_sink_state().to_json()),
                "sinkReady" => Ok(Value::Bool(false)),
                "setVolume" | "setMuted" => Err(AppletError {
                    kind: tinshell_ipc::applets::AppletErrorKind::Denied,
                    message: "volume writes need the session audio server".to_string(),
                }),
                other => unknown("volume", other),
            };
        }
        self.inner.call(member, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ipc::applets::AppletErrorKind;

    #[test]
    fn readiness_gate_rejects_unbound_endpoints() {
        assert!(!sink_ready(0, 0));
        assert!(!sink_ready(73, 0));
        assert!(sink_ready(73, 2));
        assert!(sink_ready(40, 1));
        assert!(!sink_ready(-1, 1));
        assert!(!sink_ready_from_value(None));
        assert!(!sink_ready_from_value(Some(
            &json!({"id": 0, "channels": []})
        )));
        assert!(!sink_ready_from_value(Some(
            &json!({"id": 73, "channels": []})
        )));
        assert!(sink_ready_from_value(Some(
            &json!({"id": 73, "channels": [{}, {}]})
        )));
    }

    #[test]
    fn device_classification_prefers_bus_then_form_factor() {
        assert_eq!(
            classify_output("bluetooth", "headset"),
            SpeakerKind::Bluetooth
        );
        assert_eq!(classify_output("usb", "speaker"), SpeakerKind::Usb);
        assert_eq!(classify_output("pci", "headset"), SpeakerKind::Headset);
        assert_eq!(classify_output("pci", "headphone"), SpeakerKind::Headset);
        assert_eq!(classify_output("pci", "phone"), SpeakerKind::Headset);
        assert_eq!(classify_output("pci", "speaker"), SpeakerKind::Speaker);
        assert_eq!(classify_output("", ""), SpeakerKind::Speaker);
    }

    #[test]
    fn wpctl_output_parsing() {
        assert_eq!(parse_wpctl_volume("Volume: 0.50\n"), Some((0.50, false)));
        assert_eq!(
            parse_wpctl_volume("Volume: 0.00 [MUTED]"),
            Some((0.0, true))
        );
        assert_eq!(parse_wpctl_volume("garbage"), None);
        let (bus, form) = parse_wpctl_inspect(
            "id 44\n  device.bus = \"bluetooth\"\n  device.form_factor = \"headset\"\n",
        );
        assert_eq!(bus, "bluetooth");
        assert_eq!(form, "headset");
        let (bus, form) = parse_wpctl_inspect("  form_factor = \"phone\"\n");
        assert_eq!(bus, "");
        assert_eq!(form, "phone");
        let (bus, form) = parse_wpctl_inspect(
            "id 83\n  device.form-factor = \"headphone\"\n  device.bus = \"bluetooth\"\n",
        );
        assert_eq!(bus, "bluetooth");
        assert_eq!(form, "headphone");
        assert_eq!(
            parse_wpctl_device_id("id 52\n  * device.id = \"83\"\n"),
            Some("83".to_string())
        );
    }

    #[test]
    fn bluetooth_sink_node_resolves_device_bus_for_ring_colour() {
        let node = "id 52, type PipeWire:Interface:Node\n  * device.id = \"83\"\n    device.api = \"bluez5\"\n    media.class = \"Audio/Sink\"\n";
        let device = "id 83, type PipeWire:Interface:Device\n  * device.bus = \"bluetooth\"\n    device.form-factor = \"headphone\"\n";
        assert_eq!(
            classify_sink_inspect(node, |id| (id == "83").then(|| device.to_string())),
            SpeakerKind::Bluetooth
        );
        assert_eq!(classify_sink_inspect(node, |_| None), SpeakerKind::Speaker);
        assert_eq!(
            classify_sink_inspect("id 9\n  * device.id = \"12\"\n", |_| Some(
                "id 12\n  device.bus = \"usb\"\n  device.form_factor = \"speaker\"\n".into()
            )),
            SpeakerKind::Usb
        );
    }

    #[test]
    fn state_json_carries_availability_and_clamps_level() {
        let state = VolumeState {
            available: true,
            volume: 76.0,
            muted: true,
            kind: SpeakerKind::Usb,
        };
        let encoded = state.to_json();
        assert_eq!(
            encoded,
            json!({"available": true, "volume": 76, "muted": true, "kind": "usb"})
        );
        assert_eq!(VolumeState::from_json(&encoded), Some(state));
        assert_eq!(
            no_sink_state().to_json(),
            json!({"available": false, "volume": 0, "muted": false, "kind": "speaker"})
        );
        assert_eq!(VolumeState::from_json(&json!({"volume": 50})), None);
        assert_eq!(SpeakerKind::parse("headset"), Some(SpeakerKind::Headset));
        assert_eq!(SpeakerKind::parse("unknown"), None);
    }

    #[test]
    fn volume_write_commands_preserve_mute_and_availability_rules() {
        fn record(commands: &mut Vec<String>, pct: f64, state: &VolumeState) {
            run_volume_level(pct, state, |args| commands.push(args.join(" ")));
        }
        let mut commands: Vec<String> = Vec::new();
        let muted = VolumeState {
            available: true,
            volume: 40.0,
            muted: true,
            kind: SpeakerKind::Speaker,
        };
        record(&mut commands, 65.0, &muted);
        assert_eq!(
            commands,
            vec![
                "set-volume @DEFAULT_AUDIO_SINK@ 0.6500",
                "set-mute @DEFAULT_AUDIO_SINK@ 0",
            ]
        );
        commands.clear();
        record(&mut commands, 0.0, &muted);
        assert_eq!(commands, vec!["set-volume @DEFAULT_AUDIO_SINK@ 0.0000"]);
        commands.clear();
        record(&mut commands, 140.0, &muted);
        assert_eq!(commands[0], "set-volume @DEFAULT_AUDIO_SINK@ 1.0000");
        commands.clear();
        let unmuted = VolumeState {
            muted: false,
            ..muted.clone()
        };
        record(&mut commands, 50.0, &unmuted);
        assert_eq!(commands, vec!["set-volume @DEFAULT_AUDIO_SINK@ 0.5000"]);
        commands.clear();
        let unavailable = VolumeState {
            available: false,
            ..muted.clone()
        };
        record(&mut commands, 50.0, &unavailable);
        record(&mut commands, f64::NAN, &muted);
        assert!(commands.is_empty());
    }

    #[test]
    fn volume_worker_coalesces_rapid_levels_and_keeps_final_mute_release() {
        use super::super::commit::LatestCommit;
        use std::sync::{Arc, Mutex, mpsc};
        use std::time::{Duration, Instant};

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Mutex::new(release_rx);
        let commands = Arc::new(Mutex::new(Vec::new()));
        let commands_for_worker = Arc::clone(&commands);
        let muted = VolumeState {
            available: true,
            volume: 40.0,
            muted: true,
            kind: SpeakerKind::Speaker,
        };
        let commit = LatestCommit::new("volume-test", move |pct: f64| {
            if pct == 10.0 {
                let _ = started_tx.send(());
                let _ = release.lock().unwrap().recv();
            }
            run_volume_level(pct, &muted, |args| {
                commands_for_worker.lock().unwrap().push(args.join(" "));
            });
        });
        commit.submit(10.0);
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first write started");
        let started = Instant::now();
        for step in 1..=100 {
            commit.submit(10.0 + f64::from(step) * 0.5);
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while commands.lock().unwrap().len() < 4 {
            assert!(Instant::now() < deadline, "timed out waiting for writes");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            *commands.lock().unwrap(),
            vec![
                "set-volume @DEFAULT_AUDIO_SINK@ 0.1000",
                "set-mute @DEFAULT_AUDIO_SINK@ 0",
                "set-volume @DEFAULT_AUDIO_SINK@ 0.6000",
                "set-mute @DEFAULT_AUDIO_SINK@ 0",
            ]
        );
    }

    #[test]
    fn domain_answers_members_and_ignores_bad_mutator_arguments() {
        let mut domain = VolumeDomain;
        assert_eq!(
            domain
                .call("sinkReady", &[json!({"id": 3, "channels": [{}]})])
                .unwrap(),
            json!(true)
        );
        assert_eq!(domain.call("sinkReady", &[]).unwrap(), json!(false));
        assert_eq!(
            domain.call("setVolume", &[json!("x")]).unwrap(),
            Value::Null
        );
        assert_eq!(domain.call("setMuted", &[json!("x")]).unwrap(), Value::Null);
        let started = std::time::Instant::now();
        let state = domain.call("volumeState", &[json!(30000)]).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "volumeState blocked the host loop"
        );
        assert!(state.get("available").is_some());
        assert!(state.get("kind").is_some());
        assert_eq!(
            domain
                .call("volumeState", &[json!("bad")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
    struct FakeVolumeProvider {
        state: Arc<Mutex<VolumeState>>,
    }

    impl VolumeProvider for FakeVolumeProvider {
        fn read(&mut self) -> VolumeState {
            self.state.lock().unwrap().clone()
        }
        fn set_level(&mut self, pct: f64) {
            let mut state = self.state.lock().unwrap();
            state.volume = pct.round();
            if pct > 0.0 {
                state.muted = false;
            }
        }
        fn set_muted(&mut self, muted: bool) {
            self.state.lock().unwrap().muted = muted;
        }
    }

    fn state_at(volume: f64, muted: bool) -> VolumeState {
        VolumeState {
            available: true,
            volume,
            muted,
            kind: SpeakerKind::Speaker,
        }
    }

    #[test]
    fn pactl_event_parser_selects_sink_server_and_card_changes() {
        assert!(volume_event_is_relevant("Event 'change' on sink #58\n"));
        assert!(volume_event_is_relevant("Event 'new' on sink #59"));
        assert!(volume_event_is_relevant("Event 'remove' on sink #59"));
        assert!(volume_event_is_relevant("Event 'change' on server #1"));
        assert!(volume_event_is_relevant("Event 'change' on card #0"));
        assert!(!volume_event_is_relevant(
            "Event 'change' on sink-input #12"
        ));
        assert!(!volume_event_is_relevant("Event 'change' on client #4"));
        assert!(!volume_event_is_relevant("random line"));
    }

    #[test]
    fn scripted_watcher_event_refreshes_volume_without_poll() {
        let shared = Arc::new(Mutex::new(state_at(20.0, false)));
        let mut domain = VolumeDomain::with_provider(Box::new(FakeVolumeProvider {
            state: Arc::clone(&shared),
        }));
        domain.state.events = Some(
            crate::domains::events::spawn_test_filtered_watch(
                "sleep 0.08; printf \"Event 'change' on sink #1\\nEvent 'change' on server #1\\n\"",
                "volumeState",
                |line| volume_event_is_relevant(line).then(|| json!({"event": [true]})),
            )
            .expect("fake pactl watch spawns"),
        );
        let _ = domain.call("volumeState", &[]);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut seen = Vec::new();
        while !seen
            .iter()
            .any(|event: &DomainEvent| event.value["volume"] == 45)
            && std::time::Instant::now() < deadline
        {
            if !seen
                .iter()
                .any(|event: &DomainEvent| event.value["volume"] == 20)
            {
                for event in domain.take_events() {
                    if event.value["volume"] == 20 {
                        seen.push(event);
                    }
                }
            } else {
                shared.lock().unwrap().volume = 45.0;
                for event in domain.take_events() {
                    seen.push(event);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            seen.iter().any(|event| event.value["volume"] == 45),
            "watcher event did not refresh volumeState: {seen:?}"
        );
    }

    struct SequencedVolumeProvider {
        state: Arc<Mutex<VolumeState>>,
        started: Arc<Mutex<Option<std::sync::mpsc::Sender<f64>>>>,
        release: Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
    }

    impl VolumeProvider for SequencedVolumeProvider {
        fn read(&mut self) -> VolumeState {
            let snapshot = self.state.lock().unwrap().clone();
            if let Some(sender) = self.started.lock().unwrap().as_ref() {
                let _ = sender.send(snapshot.volume);
            }
            let _ = self
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2));
            snapshot
        }
        fn set_level(&mut self, pct: f64) {
            let mut state = self.state.lock().unwrap();
            state.volume = pct.round();
        }
        fn set_muted(&mut self, muted: bool) {
            self.state.lock().unwrap().muted = muted;
        }
    }

    #[test]
    fn watcher_event_during_inflight_read_keeps_publishing_follow_up_values() {
        let shared = Arc::new(Mutex::new(state_at(20.0, false)));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut domain = VolumeDomain::with_provider(Box::new(SequencedVolumeProvider {
            state: Arc::clone(&shared),
            started: Arc::new(Mutex::new(Some(started_tx))),
            release: Arc::new(Mutex::new(release_rx)),
        }));
        let (watch, events) = crate::domains::events::spawn_test_channel_watch();
        domain.state.events = Some(watch);
        let _ = domain.call("volumeState", &[]);
        assert_eq!(
            started_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("first probe started"),
            20.0
        );
        events
            .send(DomainEvent::new("volumeState", json!({"event": [true]})))
            .unwrap();
        assert!(
            domain.take_events().is_empty(),
            "watcher event schedules a refresh without a completed value"
        );
        shared.lock().unwrap().volume = 35.0;
        release_tx.send(()).unwrap();
        assert_eq!(
            started_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("follow-up probe started"),
            35.0
        );
        let first = domain.take_events();
        let published_first = first
            .iter()
            .any(|event| event.member == "volumeState" && event.value["volume"] == 20);
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut published_second = false;
        while !published_second && std::time::Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "volumeState" && event.value["volume"] == 35 {
                    published_second = true;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            published_first,
            "in-flight probe was discarded by a rapid watcher event: {first:?}"
        );
        assert!(published_second, "follow-up probe did not publish 35");
    }

    struct GatedVolumeProvider {
        state: Arc<Mutex<VolumeState>>,
        started: Arc<Mutex<Option<std::sync::mpsc::Sender<()>>>>,
        release: Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
        first: Arc<std::sync::atomic::AtomicBool>,
    }

    impl VolumeProvider for GatedVolumeProvider {
        fn read(&mut self) -> VolumeState {
            if self.first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                if let Some(sender) = self.started.lock().unwrap().as_ref() {
                    let _ = sender.send(());
                }
                let _ = self
                    .release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2));
            }
            self.state.lock().unwrap().clone()
        }
        fn set_level(&mut self, pct: f64) {
            let mut state = self.state.lock().unwrap();
            state.volume = pct.round();
        }
        fn set_muted(&mut self, muted: bool) {
            self.state.lock().unwrap().muted = muted;
        }
    }

    #[test]
    fn own_write_discards_stale_inflight_probe_and_publishes_fresh_value() {
        let shared = Arc::new(Mutex::new(state_at(20.0, false)));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut domain = VolumeDomain::with_provider(Box::new(GatedVolumeProvider {
            state: Arc::clone(&shared),
            started: Arc::new(Mutex::new(Some(started_tx))),
            release: Arc::new(Mutex::new(release_rx)),
            first: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        }));
        let _ = domain.call("volumeState", &[]);
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first probe started");
        let _ = domain.call("setVolume", &[json!(50)]);
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while !events
            .iter()
            .any(|event: &DomainEvent| event.value["volume"] == 50)
            && std::time::Instant::now() < deadline
        {
            events.extend(domain.take_events());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            events.iter().any(|event| event.value["volume"] == 50),
            "fresh own-write value not published: {events:?}"
        );
        assert!(
            !events.iter().any(|event| event.value["volume"] == 20),
            "stale in-flight probe was published: {events:?}"
        );
    }
    #[test]
    fn rapid_coalesced_writes_clear_pending_and_publish_final_level() {
        let shared = Arc::new(Mutex::new(state_at(20.0, false)));
        let mut domain = VolumeDomain::with_provider(Box::new(FakeVolumeProvider {
            state: Arc::clone(&shared),
        }));
        for value in [10, 20, 30, 40] {
            domain.call("setVolume", &[json!(value)]).unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut final_seen = false;
        while !final_seen && std::time::Instant::now() < deadline {
            for event in domain.take_events() {
                if event.member == "volumeState" && event.value["volume"] == 40 {
                    final_seen = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(final_seen, "coalesced writes left a stale pending guard");
    }
}
