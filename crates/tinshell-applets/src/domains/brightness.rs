//! Screen backlight domain.

use std::sync::OnceLock;

use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::commit::LatestCommit;
use super::fs::{list_dir_entries, read_file_trimmed, run_bounded};
use super::{Domain, unknown};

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

fn read_screen() -> f64 {
    read_screen_in(BACKLIGHT_ROOT)
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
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

fn brightness_commit() -> &'static LatestCommit<f64> {
    static COMMIT: OnceLock<LatestCommit<f64>> = OnceLock::new();
    COMMIT.get_or_init(|| {
        LatestCommit::new("brightness-commit", |pct| {
            apply_screen_brightness_in(BACKLIGHT_ROOT, pct, write_via_logind);
        })
    })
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

fn set_screen_brightness(pct: f64) {
    if !pct.is_finite() {
        return;
    }
    brightness_commit().submit(pct);
}

pub struct BrightnessDomain;

impl Domain for BrightnessDomain {
    fn name(&self) -> &'static str {
        "brightness"
    }

    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("brightness", member);
        }
        match member {
            "brightnessState" => Ok(json!({"screen": read_screen()})),
            "setScreenBrightness" => {
                let pct = args
                    .first()
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_arg("setScreenBrightness expects a number"))?;
                if !pct.is_finite() {
                    return Err(bad_arg("brightness must be finite"));
                }
                set_screen_brightness(pct);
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
}
