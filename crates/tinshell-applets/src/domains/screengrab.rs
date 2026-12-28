//! Capture geometry, stills and video recording domain.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::run_bounded;
use super::screengrab_naming::expand_tilde;
use super::{Domain, DomainEvent, bad_arg, unknown};

const DEFAULT_FRAMERATE: f64 = 60.0;
const DEFAULT_VAAPI_DEVICE: &str = "/dev/dri/renderD128";

#[derive(Debug, Clone)]
struct Recording {
    pid: u32,
    start_us: i64,
}

struct CaptureState {
    recording: Option<Recording>,
    capture_active: bool,
    show_dock: bool,
}

static STATE: Mutex<CaptureState> = Mutex::new(CaptureState {
    recording: None,
    capture_active: false,
    show_dock: true,
});

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros() as i64)
        .unwrap_or(0)
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// Effective dock visibility while a capture runs.
pub fn dock_visible_effective(show_dock: bool, capture_active: bool) -> bool {
    show_dock || !capture_active
}

/// Format the focused monitor geometry from `hyprctl -j monitors` output.
pub fn parse_focused_monitor_geo(stdout: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(stdout).ok()?;
    let monitors = parsed.as_array()?;
    let monitor = monitors
        .iter()
        .find(|monitor| monitor.get("focused").and_then(Value::as_bool) == Some(true))
        .or_else(|| monitors.first())?;
    let number = |key: &str| monitor.get(key).and_then(Value::as_f64);
    let scale = number("scale").filter(|value| *value != 0.0).unwrap_or(1.0);
    Some(format!(
        "{},{} {}x{}",
        js_round(number("x")? / scale),
        js_round(number("y")? / scale),
        js_round(number("width")? / scale),
        js_round(number("height")? / scale)
    ))
}

/// Format the focused window geometry from `hyprctl -j activewindow` output.
pub fn parse_focused_window_geo(stdout: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(stdout).ok()?;
    if parsed.get("mapped").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let at = parsed.get("at").and_then(Value::as_array)?;
    let size = parsed.get("size").and_then(Value::as_array)?;
    let x = at.first().and_then(Value::as_f64)?;
    let y = at.get(1).and_then(Value::as_f64)?;
    let width = size.first().and_then(Value::as_f64)?;
    let height = size.get(1).and_then(Value::as_f64)?;
    Some(format!(
        "{},{} {}x{}",
        js_round(x),
        js_round(y),
        js_round(width),
        js_round(height)
    ))
}

/// Normalize `slurp` selection geometry.
pub fn parse_slurp_geo(stdout: &str) -> Option<String> {
    let geo = stdout.trim();
    if geo.is_empty() {
        None
    } else {
        Some(geo.to_string())
    }
}

/// Video encoder name for the codec and hardware preference.
pub fn pick_video_codec(hw: bool, codec: &str) -> &'static str {
    if hw {
        if codec == "vp9" {
            return "vp9_vaapi";
        }
        if codec == "av1" {
            return "av1_vaapi";
        }
        return "h264_vaapi";
    }
    if codec == "vp9" {
        return "libvpx-vp9";
    }
    "libx264"
}

/// Recording geometry and encoder selection for one recorder argv.
pub struct RecorderOptions<'a> {
    pub geo: Option<&'a str>,
    pub file: &'a str,
    pub hw: bool,
    pub codec: &'a str,
    pub crf: i64,
    pub framerate: f64,
    pub vaapi_device: &'a str,
    pub audio: bool,
}

/// Build one recorder argv for the given geometry and options.
pub fn build_recorder_args(options: &RecorderOptions<'_>) -> Vec<String> {
    let RecorderOptions {
        geo,
        file,
        hw,
        codec,
        crf,
        framerate,
        vaapi_device,
        audio,
    } = *options;
    let mut args = vec!["wf-recorder".to_string()];
    if let Some(geo) = geo {
        args.push("-g".to_string());
        args.push(geo.to_string());
    }
    args.push("-r".to_string());
    args.push(format!("{}", js_round(framerate) as i64));
    args.push("-c".to_string());
    args.push(pick_video_codec(hw, codec).to_string());
    if hw {
        args.push("-d".to_string());
        args.push(vaapi_device.to_string());
        args.push("-p".to_string());
        args.push("rate_control=CQP".to_string());
        args.push("-p".to_string());
        args.push(format!("qp={crf}"));
    } else {
        args.push("-p".to_string());
        args.push(format!("crf={crf}"));
    }
    if audio {
        args.push("-a".to_string());
    }
    args.push("-f".to_string());
    args.push(file.to_string());
    args
}

/// Build one still-capture argv for grim.
pub fn build_still_args(
    geo: Option<&str>,
    file: &str,
    is_jpeg: bool,
    jpeg_quality: f64,
    cursor: bool,
) -> Vec<String> {
    let mut args = vec!["grim".to_string()];
    if let Some(geo) = geo {
        args.push("-g".to_string());
        args.push(geo.to_string());
    }
    args.push("-t".to_string());
    args.push(if is_jpeg { "jpeg" } else { "png" }.to_string());
    if is_jpeg {
        args.push("-q".to_string());
        args.push(format!("{}", js_round(jpeg_quality) as i64));
    }
    if cursor {
        args.push("-c".to_string());
    }
    args.push(file.to_string());
    args
}

fn resolve_geometry(mode: &str) -> Option<String> {
    match mode {
        "fullscreen" => {
            let output = run_bounded("hyprctl", &["-j", "monitors"], 2000).ok()?;
            parse_focused_monitor_geo(&output.stdout)
        }
        "window" => {
            let output = run_bounded("hyprctl", &["-j", "activewindow"], 2000).ok()?;
            if !output.success {
                return None;
            }
            parse_focused_window_geo(&output.stdout)
        }
        "select" => {
            let output = run_bounded("slurp", &[], 30_000).ok()?;
            if !output.success {
                return None;
            }
            let geo = parse_slurp_geo(&output.stdout)?;
            let dims = geo.split(' ').next_back().unwrap_or("");
            let mut sizes = dims.split('x');
            let width = sizes
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let height = sizes
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            if width >= 2.0 && height >= 2.0 {
                Some(geo)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn take_still(geo: Option<&str>, file: &str) -> bool {
    if let Some(parent) = std::path::Path::new(file).parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(expand_tilde(&parent.to_string_lossy()));
    }
    let args = build_still_args(geo, file, false, 80.0, false);
    let command = &args[0];
    let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
    match run_bounded(command, &rest, 10_000) {
        Ok(output) => output.success,
        Err(_) => false,
    }
}

fn start_recording(geo: Option<&str>, file: &str) -> bool {
    let args = build_recorder_args(&RecorderOptions {
        geo,
        file,
        hw: true,
        codec: "h264",
        crf: 23,
        framerate: DEFAULT_FRAMERATE,
        vaapi_device: DEFAULT_VAAPI_DEVICE,
        audio: false,
    });
    let child = Command::new(&args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = child else {
        return false;
    };
    let pid = child.id();
    if let Ok(mut state) = STATE.lock() {
        state.recording = Some(Recording {
            pid,
            start_us: now_us(),
        });
        state.capture_active = true;
        return true;
    }
    false
}

fn stop_recording() {
    let pid = match STATE.lock() {
        Ok(mut state) => {
            let pid = state.recording.take().map(|recording| recording.pid);
            state.capture_active = false;
            pid
        }
        Err(_) => None,
    };
    if let Some(pid) = pid {
        let pid_text = pid.to_string();
        let _ = run_bounded("kill", &["-INT", pid_text.as_str()], 1000);
    }
}

fn recording_state_value(recording: Option<&Recording>) -> Value {
    match recording {
        Some(recording) => json!({"recording": true, "startUs": recording.start_us}),
        None => json!({"recording": false, "startUs": Value::Null}),
    }
}

fn optional_string(args: &[Value], index: usize) -> Result<Option<String>, AppletError> {
    match args.get(index) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(bad_arg(&format!("argument {index} must be a string"))),
    }
}

pub struct ScreengrabDomain {
    events: Arc<Mutex<Vec<DomainEvent>>>,
    wake: Option<super::events::WakeFlag>,
}

impl Default for ScreengrabDomain {
    fn default() -> Self {
        Self {
            events: Arc::new(Mutex::new(Vec::new())),
            wake: None,
        }
    }
}

impl ScreengrabDomain {
    fn push_event(&self, member: &'static str, value: Value) {
        if let Ok(mut events) = self.events.lock() {
            events.push(DomainEvent::new(member, value));
        }
        super::events::notify_wake(&self.wake);
    }
}

impl Domain for ScreengrabDomain {
    fn name(&self) -> &'static str {
        "screengrab"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "isRecording",
            "recordingStartUs",
            "recordingState",
            "showDockState",
            "subscribeRecording",
            "dockVisibleEffective",
            "syncShowDock",
            "subscribeShowDock",
            "resolveGeometry",
            "takeStill",
            "startRecording",
            "stopRecording",
            "expandTilde",
        ]
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake);
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        self.events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("screengrab", member);
        }
        if let Some(result) = self.call_state_query(member) {
            return result;
        }
        self.call_control(member, args)
    }
}

fn args_first_bool(args: &[Value]) -> bool {
    args.first().and_then(Value::as_bool).unwrap_or(true)
}

impl ScreengrabDomain {
    fn call_state_query(&mut self, member: &str) -> Option<Result<Value, AppletError>> {
        let lock = || {
            STATE.lock().map_err(|_| AppletError {
                kind: AppletErrorKind::CallFailed,
                message: "capture state lock poisoned".to_string(),
            })
        };
        Some(match member {
            "isRecording" => lock().map(|state| json!(state.recording.is_some())),
            "recordingStartUs" => lock().map(|state| match &state.recording {
                Some(recording) => json!(recording.start_us),
                None => Value::Null,
            }),
            "recordingState" | "subscribeRecording" => {
                lock().map(|state| recording_state_value(state.recording.as_ref()))
            }
            "showDockState" | "subscribeShowDock" => lock().map(|state| json!(state.show_dock)),
            "dockVisibleEffective" => lock().map(|state| {
                json!(dock_visible_effective(
                    state.show_dock,
                    state.capture_active
                ))
            }),
            _ => return None,
        })
    }

    fn call_control(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "syncShowDock" => self.sync_show_dock(args),
            "resolveGeometry" => {
                let mode = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("resolveGeometry expects a mode"))?;
                if !matches!(mode, "fullscreen" | "window" | "select") {
                    return Err(bad_arg("unknown capture mode"));
                }
                Ok(match resolve_geometry(mode) {
                    Some(geo) => json!(geo),
                    None => Value::Null,
                })
            }
            "takeStill" => {
                let geo = optional_string(args, 0)?;
                let file = args
                    .get(1)
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("takeStill expects a file path"))?;
                Ok(json!(take_still(geo.as_deref(), file)))
            }
            "startRecording" => self.start_recording(args),
            "stopRecording" => self.stop_recording(),
            "expandTilde" => {
                let path = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("expandTilde expects a path"))?;
                Ok(json!(expand_tilde(path)))
            }
            _ => unreachable!(),
        }
    }

    fn sync_show_dock(&mut self, args: &[Value]) -> Result<Value, AppletError> {
        let mut changed = false;
        if let Some(show_dock) = args.first().and_then(Value::as_bool)
            && let Ok(mut state) = STATE.lock()
        {
            changed = state.show_dock != show_dock;
            state.show_dock = show_dock;
        }
        if changed {
            self.push_event("showDockState", json!(args_first_bool(args)));
        }
        Ok(Value::Null)
    }

    fn start_recording(&mut self, args: &[Value]) -> Result<Value, AppletError> {
        let geo = optional_string(args, 0)?;
        let file = args
            .get(1)
            .and_then(Value::as_str)
            .ok_or_else(|| bad_arg("startRecording expects a file path"))?;
        let ok = start_recording(geo.as_deref(), file);
        if ok {
            let value = STATE
                .lock()
                .map(|state| recording_state_value(state.recording.as_ref()))
                .unwrap_or_else(|_| json!({"recording": false, "startUs": Value::Null}));
            self.push_event("recordingState", value);
        }
        Ok(json!(ok))
    }

    fn stop_recording(&mut self) -> Result<Value, AppletError> {
        let was = STATE
            .lock()
            .map(|state| state.recording.is_some())
            .unwrap_or(false);
        stop_recording();
        if was {
            self.push_event(
                "recordingState",
                json!({"recording": false, "startUs": Value::Null}),
            );
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_geometry_divides_by_scale_and_rounds() {
        let output = r#"[
            {"focused":false,"x":0,"y":0,"width":100,"height":100,"scale":1},
            {"focused":true,"x":2880,"y":0,"width":2880,"height":1800,"scale":2}
        ]"#;
        assert_eq!(
            parse_focused_monitor_geo(output),
            Some("1440,0 1440x900".to_string())
        );
        assert_eq!(
            parse_focused_monitor_geo(r#"[{"x":0,"y":0,"width":10,"height":20}]"#),
            Some("0,0 10x20".to_string())
        );
        assert_eq!(parse_focused_monitor_geo("[]"), None);
        assert_eq!(parse_focused_monitor_geo("not json"), None);
    }

    #[test]
    fn window_geometry_requires_mapped_flag_and_arrays() {
        assert_eq!(
            parse_focused_window_geo(r#"{"mapped":true,"at":[10.4,20.6],"size":[800,600]}"#),
            Some("10,21 800x600".to_string())
        );
        assert_eq!(
            parse_focused_window_geo(r#"{"mapped":false,"at":[10,20],"size":[800,600]}"#),
            None
        );
        assert_eq!(
            parse_focused_window_geo(r#"{"mapped":true,"at":[10],"size":[800,600]}"#),
            None
        );
        assert_eq!(
            parse_focused_window_geo(r#"{"mapped":true,"at":[10,20]}"#),
            None
        );
    }

    #[test]
    fn slurp_geometry_trims_and_rejects_empty() {
        assert_eq!(
            parse_slurp_geo("  10,20 300x400 \n"),
            Some("10,20 300x400".to_string())
        );
        assert_eq!(parse_slurp_geo("   "), None);
    }

    #[test]
    fn codec_and_argument_building_match_recorder_contract() {
        assert_eq!(pick_video_codec(true, "h264"), "h264_vaapi");
        assert_eq!(pick_video_codec(true, "vp9"), "vp9_vaapi");
        assert_eq!(pick_video_codec(true, "av1"), "av1_vaapi");
        assert_eq!(pick_video_codec(false, "h264"), "libx264");
        assert_eq!(pick_video_codec(false, "vp9"), "libvpx-vp9");
        assert_eq!(pick_video_codec(false, "av1"), "libx264");

        let hw = build_recorder_args(&RecorderOptions {
            geo: Some("0,0 100x100"),
            file: "/tmp/out.mp4",
            hw: true,
            codec: "h264",
            crf: 23,
            framerate: 59.6,
            vaapi_device: "/dev/dri/renderD128",
            audio: true,
        });
        assert_eq!(
            hw.iter().map(String::as_str).collect::<Vec<_>>(),
            vec![
                "wf-recorder",
                "-g",
                "0,0 100x100",
                "-r",
                "60",
                "-c",
                "h264_vaapi",
                "-d",
                "/dev/dri/renderD128",
                "-p",
                "rate_control=CQP",
                "-p",
                "qp=23",
                "-a",
                "-f",
                "/tmp/out.mp4"
            ]
        );
        let sw = build_recorder_args(&RecorderOptions {
            geo: None,
            file: "/tmp/out.webm",
            hw: false,
            codec: "vp9",
            crf: 18,
            framerate: 60.0,
            vaapi_device: "",
            audio: false,
        });
        assert_eq!(
            sw.iter().map(String::as_str).collect::<Vec<_>>(),
            vec![
                "wf-recorder",
                "-r",
                "60",
                "-c",
                "libvpx-vp9",
                "-p",
                "crf=18",
                "-f",
                "/tmp/out.webm"
            ]
        );
    }

    #[test]
    fn still_arguments_switch_format_quality_and_cursor() {
        let png = build_still_args(Some("0,0 10x10"), "/tmp/a.png", false, 80.0, false);
        assert_eq!(
            png.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["grim", "-g", "0,0 10x10", "-t", "png", "/tmp/a.png"]
        );
        let jpg = build_still_args(None, "/tmp/a.jpg", true, 79.6, true);
        assert_eq!(
            jpg.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["grim", "-t", "jpeg", "-q", "80", "-c", "/tmp/a.jpg"]
        );
    }

    #[test]
    fn dock_visibility_hides_only_during_capture_when_toggle_is_off() {
        assert!(dock_visible_effective(true, true));
        assert!(dock_visible_effective(true, false));
        assert!(dock_visible_effective(false, false));
        assert!(!dock_visible_effective(false, true));
    }

    #[test]
    fn domain_answers_safe_members_and_errors() {
        let mut domain = ScreengrabDomain::default();
        assert_eq!(domain.call("expandTilde", &[json!("~/x")]).unwrap(), {
            let home = std::env::var("HOME").unwrap_or_default();
            json!(format!("{home}/x"))
        });
        assert_eq!(domain.call("isRecording", &[]).unwrap(), json!(false));
        assert_eq!(domain.call("recordingStartUs", &[]).unwrap(), Value::Null);
        assert_eq!(
            domain.call("recordingState", &[]).unwrap(),
            json!({"recording": false, "startUs": Value::Null})
        );
        assert_eq!(domain.call("showDockState", &[]).unwrap(), json!(true));
        assert_eq!(
            domain.call("dockVisibleEffective", &[]).unwrap(),
            json!(true)
        );
        assert_eq!(
            domain
                .call("resolveGeometry", &[json!("bogus")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("takeStill", &[Value::Null]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }

    #[test]
    fn sync_show_dock_pushes_state_change_event_once() {
        let mut domain = ScreengrabDomain::default();
        let wake = Arc::new(std::sync::atomic::AtomicBool::new(false));
        domain.attach_wake(crate::domains::events::WakeFlag::from(Arc::clone(&wake)));
        assert!(!domain.needs_poll());
        assert!(domain.take_events().is_empty());
        domain.call("syncShowDock", &[json!(false)]).unwrap();
        assert!(wake.load(std::sync::atomic::Ordering::SeqCst));
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "showDockState");
        assert_eq!(events[0].value, json!(false));
        assert_eq!(domain.call("showDockState", &[]).unwrap(), json!(false));
        domain.call("syncShowDock", &[json!(false)]).unwrap();
        assert!(domain.take_events().is_empty());
        domain.call("syncShowDock", &[json!(true)]).unwrap();
        assert_eq!(domain.take_events().len(), 1);
    }
}
