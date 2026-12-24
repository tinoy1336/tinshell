//! GPU runtime status and uptime domain.

use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::{list_dir_entries, read_file_trimmed};
use super::{Domain, unknown};

const PCI_ROOT: &str = "/sys/bus/pci/devices";

/// Colour bucket for one GPU runtime power status.
pub fn gpu_colour(status: Option<&str>) -> &'static str {
    match status {
        None | Some("") => "none",
        Some("active") => "red",
        Some("suspended") => "green",
        Some(_) => "yellow",
    }
}

/// Seconds since boot from the first field of `/proc/uptime`.
pub fn parse_uptime(raw: &str) -> Option<f64> {
    let seconds = raw.split_whitespace().next()?.parse::<f64>().ok()?;
    seconds.is_finite().then_some(seconds)
}

/// Runtime status path of the first NVIDIA PCI device under `root`.
pub fn find_gpu_runtime_path_in(root: &str) -> Option<String> {
    for device in list_dir_entries(root) {
        let base = format!("{root}/{device}");
        if read_file_trimmed(format!("{base}/vendor")) != "0x10de" {
            continue;
        }
        let path = format!("{base}/power/runtime_status");
        if !read_file_trimmed(&path).is_empty() {
            return Some(path);
        }
    }
    None
}

fn read_gpu_status() -> Option<String> {
    let path = find_gpu_runtime_path_in(PCI_ROOT)?;
    let value = read_file_trimmed(path);
    if value.is_empty() { None } else { Some(value) }
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

pub struct SystemDomain;

impl Domain for SystemDomain {
    fn name(&self) -> &'static str {
        "system"
    }

    fn members(&self) -> &'static [&'static str] {
        &["gpuColour", "systemUptime", "systemTick"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("system", member);
        }
        match member {
            "gpuColour" => {
                let status = match args.first() {
                    None | Some(Value::Null) => None,
                    Some(Value::String(text)) => Some(text.as_str()),
                    Some(_) => return Err(bad_arg("gpu status must be a string or null")),
                };
                Ok(json!(gpu_colour(status)))
            }
            "systemUptime" => {
                let raw = read_file_trimmed("/proc/uptime");
                Ok(match parse_uptime(&raw) {
                    Some(seconds) => json!(seconds),
                    None => Value::Null,
                })
            }
            "systemTick" => Ok(json!({"gpuStatus": read_gpu_status()})),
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
        let root = std::env::temp_dir().join(format!("tinshell-sys-{}-{n}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn gpu_colour_maps_known_and_unknown_statuses() {
        assert_eq!(gpu_colour(None), "none");
        assert_eq!(gpu_colour(Some("")), "none");
        assert_eq!(gpu_colour(Some("active")), "red");
        assert_eq!(gpu_colour(Some("suspended")), "green");
        assert_eq!(gpu_colour(Some("unknown")), "yellow");
    }

    #[test]
    fn uptime_parses_first_field_and_rejects_garbage() {
        assert_eq!(parse_uptime("12345.67 999.00\n"), Some(12345.67));
        assert_eq!(parse_uptime(""), None);
        assert_eq!(parse_uptime("nope 1"), None);
        assert_eq!(parse_uptime("inf"), None);
    }

    #[test]
    fn finds_nvidia_runtime_status_fixture() {
        let root = fixture_root();
        let amd = root.join("0000:00:01.0");
        fs::create_dir_all(&amd).unwrap();
        fs::write(amd.join("vendor"), "0x1002\n").unwrap();
        let nv = root.join("0000:c4:00.0");
        fs::create_dir_all(nv.join("power")).unwrap();
        fs::write(nv.join("vendor"), "0x10de\n").unwrap();
        fs::write(nv.join("power/runtime_status"), "suspended\n").unwrap();
        let path = find_gpu_runtime_path_in(root.to_str().unwrap()).unwrap();
        assert!(path.ends_with("0000:c4:00.0/power/runtime_status"));
        assert_eq!(read_file_trimmed(&path), "suspended");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn domain_answers_colour_uptime_tick_and_errors() {
        let mut domain = SystemDomain;
        assert_eq!(
            domain.call("gpuColour", &[json!("active")]).unwrap(),
            json!("red")
        );
        assert_eq!(
            domain.call("gpuColour", &[Value::Null]).unwrap(),
            json!("none")
        );
        let uptime = domain.call("systemUptime", &[]).unwrap();
        assert!(uptime.as_f64().is_some_and(|value| value >= 0.0));
        let tick = domain.call("systemTick", &[]).unwrap();
        assert!(tick.get("gpuStatus").is_some());
        assert_eq!(
            domain.call("gpuColour", &[json!(1)]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
}
