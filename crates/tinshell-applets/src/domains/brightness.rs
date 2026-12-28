//! Screen backlight domain.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tinshell_ipc::applets::AppletError;

use super::commit::LatestCommit;
use super::fs::{list_dir_entries, read_file_trimmed, run_bounded};
use super::{Domain, DomainEvent, bad_arg, unknown};

const BACKLIGHT_ROOT: &str = "/sys/class/backlight";
const PLACEHOLDER_SCREEN: u8 = 100;

/// One backlight device discovered under the class directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightnessDevice {
    pub name: String,
    pub sysfs_path: String,
    pub max_brightness: u32,
}

/// Whether a reading reaches subscribers.
pub fn publish_brightness_read(first_read: bool, has_device: bool, last: f64, screen: f64) -> bool {
    (first_read && has_device) || screen != last
}

/// Discover backlight devices under `root`. A missing or invalid maximum reads as 255.
pub fn discover_devices_in(root: &str) -> Vec<BrightnessDevice> {
    let mut devices = Vec::new();
    for name in list_dir_entries(root) {
        let sysfs_path = format!("{root}/{name}");
        let raw_max = read_file_trimmed(format!("{sysfs_path}/max_brightness"));
        let max_brightness = raw_max
            .parse::<u32>()
            .ok()
            .filter(|v| *v > 0)
            .unwrap_or(255);
        devices.push(BrightnessDevice {
            name,
            sysfs_path,
            max_brightness,
        });
    }
    devices
}

/// Screen level carried by a `brightnessState` reply.
pub fn brightness_screen_from_json(value: &Value) -> Option<f64> {
    let screen = value.get("screen")?.as_f64()?;
    screen.is_finite().then(|| screen.clamp(0.0, 100.0))
}

/// Screen level from one brightness value and device maximum.
pub fn level_from_raw(raw: &str, max_brightness: u32) -> Option<f64> {
    let value = raw.parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    let max = if max_brightness == 0 {
        255
    } else {
        max_brightness
    };
    Some(((value / f64::from(max)) * 100.0).round())
}

/// Read the screen level for the devices under `root`.
pub fn read_screen_in(root: &str) -> f64 {
    let devices = discover_devices_in(root);
    let mut screen = f64::from(PLACEHOLDER_SCREEN);
    for device in &devices {
        let raw = read_file_trimmed(format!("{}/brightness", device.sysfs_path));
        if let Some(level) = level_from_raw(&raw, device.max_brightness) {
            screen = level;
        }
    }
    screen
}

fn write_via_logind(device: &BrightnessDevice, raw: u32) {
    let raw = raw.to_string();
    let args = [
        "--system",
        "call",
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
        "SetBrightness",
        "ssu",
        "backlight",
        &device.name,
        &raw,
    ];
    let _ = run_bounded("busctl", &args, 1000);
}

fn seed_last(last: &Mutex<Option<f64>>, value: f64) {
    if let Ok(mut slot) = last.lock() {
        *slot = Some(value);
    }
}

fn apply_screen_brightness_in(root: &str, pct: f64, mut write: impl FnMut(&BrightnessDevice, u32)) {
    if !pct.is_finite() {
        return;
    }
    let clamped = pct.clamp(0.0, 100.0);
    for device in discover_devices_in(root) {
        let raw = ((clamped / 100.0) * f64::from(device.max_brightness)).round() as u32;
        write(&device, raw);
    }
}

/// Apply a percentage to every device discovered under `root`.
pub fn set_screen_brightness_in(root: &str, pct: f64) {
    apply_screen_brightness_in(root, pct, write_via_logind);
}

/// True for kernel backlight uevent lines emitted by `udevadm monitor`.
pub fn brightness_event_is_relevant(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("KERNEL[") && line.contains("backlight")
}

struct BrightnessInner {
    root: String,
    last: Arc<Mutex<Option<f64>>>,
    commit: LatestCommit<f64>,
}

impl BrightnessInner {
    fn new(
        root: String,
        last: Option<f64>,
        mut write: impl FnMut(&BrightnessDevice, u32) + Send + 'static,
    ) -> Self {
        let last = Arc::new(Mutex::new(last));
        let commit_root = root.clone();
        let commit_last = Arc::clone(&last);
        let commit = LatestCommit::new("brightness-commit", move |pct: f64| {
            let clamped = pct.clamp(0.0, 100.0);
            apply_screen_brightness_in(&commit_root, clamped, |device, raw| write(device, raw));
            seed_last(&commit_last, clamped.round());
        });
        Self { root, last, commit }
    }

    fn read(&self) -> f64 {
        read_screen_in(&self.root)
    }

    fn observe(&self, screen: f64) -> Option<f64> {
        let mut slot = self.last.lock().ok()?;
        if *slot == Some(screen) {
            return None;
        }
        *slot = Some(screen);
        Some(screen)
    }
}

#[derive(Default)]
struct BrightnessDomainState {
    inner: Option<BrightnessInner>,
    events: Option<super::events::DbusWatch>,
    wake: Option<super::events::WakeFlag>,
}

impl BrightnessDomainState {
    fn state(&mut self) -> &mut BrightnessInner {
        self.inner.get_or_insert_with(|| {
            let initial = read_screen_in(BACKLIGHT_ROOT);
            BrightnessInner::new(BACKLIGHT_ROOT.to_string(), Some(initial), write_via_logind)
        })
    }
}

#[derive(Default)]
pub struct BrightnessDomain {
    state: BrightnessDomainState,
}

#[allow(non_upper_case_globals)]
pub const BrightnessDomain: BrightnessDomain = BrightnessDomain {
    state: BrightnessDomainState {
        inner: None,
        events: None,
        wake: None,
    },
};

impl BrightnessDomain {
    /// Build a domain reading devices under an explicit backlight root.
    pub fn with_root(root: &str) -> Self {
        let initial = read_screen_in(root);
        Self {
            state: BrightnessDomainState {
                inner: Some(BrightnessInner::new(
                    root.to_string(),
                    Some(initial),
                    write_via_logind,
                )),
                events: None,
                wake: None,
            },
        }
    }

    /// Build a domain with an explicit backlight root and writer for tests.
    pub fn with_root_writer(
        root: &str,
        write: impl FnMut(&BrightnessDevice, u32) + Send + 'static,
    ) -> Self {
        let initial = read_screen_in(root);
        Self {
            state: BrightnessDomainState {
                inner: Some(BrightnessInner::new(root.to_string(), Some(initial), write)),
                events: None,
                wake: None,
            },
        }
    }
}

impl Domain for BrightnessDomain {
    fn name(&self) -> &'static str {
        "brightness"
    }

    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        if self.state.events.is_none() {
            let wake = self.state.wake.clone();
            self.state.events = super::events::spawn_udev_backlight_watch(
                "brightnessState",
                |line| brightness_event_is_relevant(line).then(|| json!({"event": [true]})),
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
        if !changed {
            return Vec::new();
        }
        let state = self.state.state();
        let screen = state.read();
        state
            .observe(screen)
            .map(|screen| {
                vec![DomainEvent::new(
                    "brightnessState",
                    json!({"screen": screen}),
                )]
            })
            .unwrap_or_default()
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("brightness", member);
        }
        match member {
            "brightnessState" => {
                let state = self.state.state();
                let screen = state.read();
                state.observe(screen);
                Ok(json!({"screen": screen}))
            }
            "setScreenBrightness" => {
                let pct = args
                    .first()
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_arg("setScreenBrightness expects a number"))?;
                if !pct.is_finite() {
                    return Err(bad_arg("brightness must be finite"));
                }
                self.state.state().commit.submit(pct);
                Ok(Value::Null)
            }
            _ => unreachable!(),
        }
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.state.wake = Some(wake);
    }

    fn needs_poll(&self) -> bool {
        false
    }
}

/// One backlight write through logind that reports the refusal.
fn write_device_brightness_logind(device: &BrightnessDevice, raw: u32) -> Result<(), String> {
    let raw_text = raw.to_string();
    let args = [
        "--system",
        "call",
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
        "SetBrightness",
        "ssu",
        "backlight",
        &device.name,
        &raw_text,
    ];
    match run_bounded("busctl", &args, 2000) {
        Ok(output) if output.success => Ok(()),
        Ok(output) => Err(if output.stderr.is_empty() {
            format!("busctl exited {:?}", output.exit_code)
        } else {
            output.stderr.clone()
        }),
        Err(error) => Err(error.to_string()),
    }
}

/// Backlight write that reports the logind result instead of queueing a blind
/// background commit. Used by the greeter, where the process may have no
/// active logind session and must surface the refusal.
pub fn write_screen_brightness_logind(root: &str, pct: f64) -> Result<(), String> {
    if !pct.is_finite() {
        return Err("brightness must be finite".to_string());
    }
    let devices = discover_devices_in(root);
    if devices.is_empty() {
        return Err("no backlight device".to_string());
    }
    for device in &devices {
        let raw =
            ((pct.clamp(0.0, 100.0) / 100.0) * f64::from(device.max_brightness)).round() as u32;
        write_device_brightness_logind(device, raw)?;
    }
    Ok(())
}

type BrightnessWriter = Arc<dyn Fn(&BrightnessDevice, u32) -> Result<(), String> + Send + Sync>;

/// Brightness domain with a synchronous, result-reporting writer.
pub struct ScopedBrightnessDomain {
    root: String,
    writer: BrightnessWriter,
}

impl ScopedBrightnessDomain {
    pub fn system_logind() -> Self {
        Self::with_root_writer(BACKLIGHT_ROOT, write_device_brightness_logind)
    }

    pub fn with_root_writer(
        root: &str,
        writer: impl Fn(&BrightnessDevice, u32) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            root: root.to_string(),
            writer: Arc::new(writer),
        }
    }
}

impl Domain for ScopedBrightnessDomain {
    fn name(&self) -> &'static str {
        "brightness"
    }

    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("brightness", member);
        }
        match member {
            "brightnessState" => Ok(json!({"screen": read_screen_in(&self.root)})),
            "setScreenBrightness" => {
                let pct = args.first().and_then(Value::as_f64).ok_or_else(|| {
                    tinshell_ipc::applets::AppletError {
                        kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                        message: "setScreenBrightness expects a number".to_string(),
                    }
                })?;
                if !pct.is_finite() {
                    return Err(tinshell_ipc::applets::AppletError {
                        kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                        message: "brightness must be finite".to_string(),
                    });
                }
                let devices = discover_devices_in(&self.root);
                if devices.is_empty() {
                    return Err(tinshell_ipc::applets::AppletError {
                        kind: tinshell_ipc::applets::AppletErrorKind::CallFailed,
                        message: "brightness setScreenBrightness: no backlight device".to_string(),
                    });
                }
                let clamped = pct.clamp(0.0, 100.0);
                for device in &devices {
                    let raw = ((clamped / 100.0) * f64::from(device.max_brightness)).round() as u32;
                    (self.writer)(device, raw).map_err(|message| {
                        tinshell_ipc::applets::AppletError {
                            kind: tinshell_ipc::applets::AppletErrorKind::CallFailed,
                            message: format!("brightness setScreenBrightness: {message}"),
                        }
                    })?;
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
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_ipc::applets::AppletErrorKind;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn fixture_root() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tinshell-brightness-{}-{n}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn publish_rule_cases_match_the_domain_contract() {
        assert!(publish_brightness_read(true, true, 100.0, 100.0));
        assert!(publish_brightness_read(true, true, 100.0, 44.0));
        assert!(!publish_brightness_read(true, false, 100.0, 100.0));
        assert!(!publish_brightness_read(false, true, 44.0, 44.0));
        assert!(publish_brightness_read(false, true, 44.0, 90.0));
    }

    #[test]
    fn fixture_device_reads_level_and_falls_back_to_maximum_255() {
        let root = fixture_root();
        let dev = root.join("intel_backlight");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("max_brightness"), "200").unwrap();
        fs::write(dev.join("brightness"), "50").unwrap();
        assert_eq!(read_screen_in(root.to_str().unwrap()), 25.0);
        let _ = fs::remove_dir_all(&root);

        let root = fixture_root();
        let dev = root.join("acpi_video0");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("max_brightness"), "x").unwrap();
        fs::write(dev.join("brightness"), "51").unwrap();
        assert_eq!(read_screen_in(root.to_str().unwrap()), 20.0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_device_answers_placeholder() {
        let root = fixture_root();
        assert_eq!(read_screen_in(root.to_str().unwrap()), 100.0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn brightness_apply_writes_every_device_with_rounded_level() {
        let root = fixture_root();
        for (name, max) in [("intel_backlight", "200"), ("acpi_video0", "100")] {
            let dev = root.join(name);
            fs::create_dir_all(&dev).unwrap();
            fs::write(dev.join("max_brightness"), max).unwrap();
            fs::write(dev.join("brightness"), "0").unwrap();
        }
        let mut writes = Vec::new();
        apply_screen_brightness_in(root.to_str().unwrap(), 25.0, |device, raw| {
            writes.push((device.name.clone(), raw));
        });
        writes.sort();
        assert_eq!(
            writes,
            vec![
                ("acpi_video0".to_string(), 25),
                ("intel_backlight".to_string(), 50)
            ]
        );
        writes.clear();
        apply_screen_brightness_in(root.to_str().unwrap(), 140.0, |device, raw| {
            writes.push((device.name.clone(), raw));
        });
        writes.sort();
        assert_eq!(
            writes,
            vec![
                ("acpi_video0".to_string(), 100),
                ("intel_backlight".to_string(), 200),
            ]
        );
        writes.clear();
        apply_screen_brightness_in(root.to_str().unwrap(), f64::NAN, |device, raw| {
            writes.push((device.name.clone(), raw));
        });
        assert!(writes.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn brightness_worker_coalesces_rapid_levels_off_caller_thread() {
        use super::super::commit::LatestCommit;
        use std::sync::{Arc, Mutex, mpsc};
        use std::time::{Duration, Instant};

        let root = fixture_root();
        let dev = root.join("intel_backlight");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("max_brightness"), "200").unwrap();
        fs::write(dev.join("brightness"), "0").unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Mutex::new(release_rx);
        let writes = Arc::new(Mutex::new(Vec::new()));
        let writes_for_worker = Arc::clone(&writes);
        let worker_root = root.clone();
        let commit = LatestCommit::new("brightness-test", move |pct: f64| {
            if pct == 10.0 {
                let _ = started_tx.send(());
                let _ = release.lock().unwrap().recv();
            }
            apply_screen_brightness_in(worker_root.to_str().unwrap(), pct, |device, raw| {
                writes_for_worker
                    .lock()
                    .unwrap()
                    .push((device.name.clone(), raw));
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
        while writes.lock().unwrap().len() < 2 {
            assert!(Instant::now() < deadline, "timed out waiting for writes");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            *writes.lock().unwrap(),
            vec![
                ("intel_backlight".to_string(), 20),
                ("intel_backlight".to_string(), 120),
            ]
        );
        drop(commit);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn domain_answers_state_and_validates_argument() {
        let mut domain = BrightnessDomain;
        let state = domain.call("brightnessState", &[]).unwrap();
        assert!(state.get("screen").and_then(Value::as_f64).is_some());
        assert_eq!(
            brightness_screen_from_json(&json!({"screen": 64})),
            Some(64.0)
        );
        assert_eq!(
            brightness_screen_from_json(&json!({"screen": 140})),
            Some(100.0)
        );
        assert_eq!(brightness_screen_from_json(&json!({})), None);
        assert_eq!(
            domain.call("setScreenBrightness", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain
                .call("setScreenBrightness", &[json!("x")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
    #[test]
    fn backlight_uevent_parser_accepts_kernel_backlight_lines() {
        assert!(brightness_event_is_relevant(
            "KERNEL[123.4] change /devices/pci0000/backlight/intel_backlight (backlight)"
        ));
        assert!(brightness_event_is_relevant(
            "KERNEL[9.1] add /devices/platform/backlight/acpi_video0 (backlight)"
        ));
        assert!(!brightness_event_is_relevant(
            "UDEV  [123.4] change /devices/x/backlight/intel_backlight (backlight)"
        ));
        assert!(!brightness_event_is_relevant(
            "KERNEL[123.4] change /devices/x/drm/card0 (drm)"
        ));
        assert!(!brightness_event_is_relevant(""));
    }

    #[test]
    fn scripted_uevent_event_pushes_fresh_brightness_state() {
        let root = fixture_root();
        let dev = root.join("intel_backlight");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("max_brightness"), "200").unwrap();
        fs::write(dev.join("brightness"), "50").unwrap();
        let root_text = root.to_str().unwrap().to_string();
        let mut domain = BrightnessDomain::with_root(&root_text);
        domain.state.events = Some(
            super::super::events::spawn_test_filtered_watch(
                "sleep 0.06; printf 'KERNEL[1] change /devices/x/backlight/intel_backlight (backlight)\\n'",
                "brightnessState",
                |line| brightness_event_is_relevant(line).then(|| json!({"event": [true]})),
            )
            .expect("fake udev watch spawns"),
        );
        fs::write(dev.join("brightness"), "100").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut events = Vec::new();
        while events.is_empty() && std::time::Instant::now() < deadline {
            events.extend(domain.take_events());
            if events.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "brightnessState");
        assert_eq!(events[0].value, json!({"screen": 50.0}));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn own_write_seeds_reading_and_suppresses_duplicate_watch_event() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let root = fixture_root();
        let dev = root.join("intel_backlight");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("max_brightness"), "200").unwrap();
        fs::write(dev.join("brightness"), "50").unwrap();
        let writes = Arc::new(AtomicUsize::new(0));
        let writes_for_writer = Arc::clone(&writes);
        let writer_dev = dev.clone();
        let root_text = root.to_str().unwrap().to_string();
        let mut domain = BrightnessDomain::with_root_writer(&root_text, move |_, raw| {
            fs::write(writer_dev.join("brightness"), raw.to_string()).unwrap();
            writes_for_writer.fetch_add(1, Ordering::SeqCst);
        });
        domain.state.events = Some(
            super::super::events::spawn_test_filtered_watch(
                "sleep 0.15; printf 'KERNEL[1] change /devices/x/backlight/intel_backlight (backlight)\\n'",
                "brightnessState",
                |line| brightness_event_is_relevant(line).then(|| json!({"event": [true]})),
            )
            .expect("fake udev watch spawns"),
        );
        domain.call("setScreenBrightness", &[json!(45)]).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while writes.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        let mut duplicate = Vec::new();
        while std::time::Instant::now() < deadline && duplicate.is_empty() {
            duplicate.extend(domain.take_events());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            duplicate.is_empty(),
            "own write should suppress the duplicate watcher event: {duplicate:?}"
        );
        assert_eq!(
            domain.call("brightnessState", &[]).unwrap(),
            json!({"screen": 45.0})
        );
        let _ = fs::remove_dir_all(&root);
    }
}
