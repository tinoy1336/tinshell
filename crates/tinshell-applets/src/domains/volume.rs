//! Default audio sink level, mute state and device class.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::commit::LatestCommit;
use super::fs::run_bounded;
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, unknown};

fn volume_probe() -> &'static AsyncProbe<Value> {
    static PROBE: OnceLock<AsyncProbe<Value>> = OnceLock::new();
    PROBE.get_or_init(|| AsyncProbe::new("volume-probe", || read_sink().to_json()))
}

fn volume_commit() -> &'static LatestCommit<f64> {
    static COMMIT: OnceLock<LatestCommit<f64>> = OnceLock::new();
    COMMIT.get_or_init(|| LatestCommit::new("volume-commit", apply_volume_value))
}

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

/// Extract bus and form factor values from `wpctl inspect` output.
pub fn parse_wpctl_inspect(output: &str) -> (String, String) {
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(
            key.trim().to_string(),
            value.trim().trim_matches('"').to_string(),
        );
    }
    let bus = values.get("device.bus").cloned().unwrap_or_default();
    let form_factor = values
        .get("device.form_factor")
        .or_else(|| values.get("form_factor"))
        .cloned()
        .unwrap_or_default();
    (bus, form_factor)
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
    let (bus, form_factor) = match run_bounded("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"], 1000)
    {
        Ok(inspect) if inspect.success => parse_wpctl_inspect(&inspect.stdout),
        _ => (String::new(), String::new()),
    };
    VolumeState {
        available: true,
        volume: ((raw_level * 100.0).round()).clamp(0.0, 100.0),
        muted,
        kind: classify_output(&bus, &form_factor),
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

fn apply_volume_value(pct: f64) {
    if !pct.is_finite() {
        return;
    }
    let state = read_sink();
    run_volume_level(pct, &state, |args| {
        let _ = run_bounded("wpctl", args, 1000);
    });
}

/// Queue the default sink level and release mute for a positive level.
pub fn set_volume_value(pct: f64) {
    if !pct.is_finite() {
        return;
    }
    volume_commit().submit(pct);
}

/// Set the default sink mute state.
pub fn set_muted_value(muted: bool) {
    if !read_sink().available {
        return;
    }
    let value = if muted { "1" } else { "0" };
    let _ = run_bounded("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", value], 1000);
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

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

pub struct VolumeDomain;

impl Domain for VolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn members(&self) -> &'static [&'static str] {
        &["sinkReady", "volumeState", "setVolume", "setMuted"]
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        let probe = volume_probe();
        let mut events = Vec::new();
        if probe.take_completed()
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
                Ok(volume_probe()
                    .get(Duration::from_millis(200))
                    .unwrap_or_else(|| no_sink_state().to_json()))
            }
            "setVolume" => {
                if let Some(pct) = args.first().and_then(Value::as_f64) {
                    set_volume_value(pct);
                }
                Ok(Value::Null)
            }
            "setMuted" => {
                if let Some(muted) = args.first().and_then(Value::as_bool) {
                    set_muted_value(muted);
                }
                Ok(Value::Null)
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
