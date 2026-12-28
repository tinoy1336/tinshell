//! GPU runtime status and uptime domain.

use std::fs;
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};
use tinshell_ipc::applets::AppletError;

use super::fs::{list_dir_entries, read_file_trimmed, run_bounded};
use super::{Domain, bad_arg, unknown};

const PCI_ROOT: &str = "/sys/bus/pci/devices";
const NVIDIA_CLIENTS_FILE: &str = "/proc/driver/nvidia/clients";
const NVIDIA_DEVICE_PREFIX: &str = "/dev/nvidia";
const NVIDIA_SMI_TIMEOUT_MS: u64 = 1000;
const NVIDIA_SMI_ARGS: [&str; 2] = [
    "--query-gpu=utilization.gpu,utilization.memory,utilization.encoder,utilization.decoder,utilization.jpeg,utilization.ofa,memory.used,memory.total",
    "--format=csv,noheader,nounits",
];

/// How available engine percentages combine into the dGPU usage ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuUsageAggregation {
    /// Any-engine busy probability across the available engines.
    #[default]
    Probability,
    /// Busiest available engine.
    Busiest,
}

impl GpuUsageAggregation {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "busiest" => Self::Busiest,
            _ => Self::Probability,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Probability => "probability",
            Self::Busiest => "busiest",
        }
    }
}

impl<'de> Deserialize<'de> for GpuUsageAggregation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(value.as_str().map(Self::parse).unwrap_or_default())
    }
}

/// Parsed NVIDIA telemetry for the main rings.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GpuSmiSample {
    pub usage_pct: Option<f64>,
    pub vram_pct: Option<f64>,
}

/// One GPU telemetry snapshot returned by `system.gpuTelemetry`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GpuTelemetry {
    pub status: Option<String>,
    pub client: bool,
    pub usage_pct: Option<f64>,
    pub vram_pct: Option<f64>,
}

impl GpuTelemetry {
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "client": self.client,
            "usagePct": self.usage_pct,
            "vramPct": self.vram_pct,
        })
    }
}

fn parse_smi_number(raw: &str) -> Option<f64> {
    let value = raw.trim().parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

/// Parse one `nvidia-smi --query-gpu` line with the any-engine probability
/// composition. VRAM is memory used over total.
pub fn parse_nvidia_smi_telemetry(raw: &str) -> GpuSmiSample {
    parse_nvidia_smi_telemetry_with(raw, GpuUsageAggregation::Probability)
}

/// Parse one `nvidia-smi --query-gpu` line. Utilization combines available
/// engine percentages per `aggregation`; VRAM is memory used over total.
pub fn parse_nvidia_smi_telemetry_with(
    raw: &str,
    aggregation: GpuUsageAggregation,
) -> GpuSmiSample {
    let Some(line) = raw.lines().find(|line| !line.trim().is_empty()) else {
        return GpuSmiSample::default();
    };
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    let engines = fields
        .iter()
        .take(6)
        .filter_map(|field| parse_smi_number(field))
        .map(|value| value.clamp(0.0, 100.0))
        .collect::<Vec<_>>();
    let usage_pct = match aggregation {
        GpuUsageAggregation::Probability => engines
            .iter()
            .map(|value| 1.0 - value / 100.0)
            .reduce(|idle_a, idle_b| idle_a * idle_b)
            .map(|idle_all| (1.0 - idle_all) * 100.0),
        GpuUsageAggregation::Busiest => engines.iter().copied().reduce(f64::max),
    };
    let vram_pct = match (
        fields.get(6).and_then(|field| parse_smi_number(field)),
        fields.get(7).and_then(|field| parse_smi_number(field)),
    ) {
        (Some(used), Some(total)) if used >= 0.0 && total > 0.0 => {
            Some(((used / total) * 100.0).clamp(0.0, 100.0))
        }
        _ => None,
    };
    GpuSmiSample {
        usage_pct,
        vram_pct,
    }
}

/// True when a readable NVIDIA clients file lists at least one client.
pub fn nvidia_clients_text_has_clients(raw: &str) -> bool {
    !raw.trim().is_empty()
}

/// True when a file descriptor symlink target names an NVIDIA device node.
pub fn is_nvidia_device_link(target: &str) -> bool {
    target.starts_with(NVIDIA_DEVICE_PREFIX)
}

/// Read an NVIDIA clients file when present; None when absent or unreadable.
pub fn nvidia_clients_file_present_at(path: impl AsRef<Path>) -> Option<bool> {
    fs::read_to_string(path)
        .ok()
        .map(|text| nvidia_clients_text_has_clients(&text))
}

/// Scan `/proc/<pid>/fd` symlinks (never opening descriptor targets) for an
/// open NVIDIA device node. Processes in other users' PID namespaces or
/// unreadable descriptor tables are skipped.
pub fn proc_fd_has_nvidia_client(root: impl AsRef<Path>, exclude_pid: Option<u32>) -> bool {
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if Some(pid) == exclude_pid {
            continue;
        }
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = fs::read_dir(fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            if target.to_str().is_some_and(is_nvidia_device_link) {
                return true;
            }
        }
    }
    false
}

fn nvidia_client_present() -> bool {
    if nvidia_clients_file_present_at(NVIDIA_CLIENTS_FILE) == Some(true) {
        return true;
    }
    proc_fd_has_nvidia_client("/proc", Some(std::process::id()))
}

/// Resolve telemetry for one runtime status and aggregation mode. Only an
/// active GPU with a genuine external client is queried, so sampling never
/// wakes or holds a suspended GPU.
pub fn gpu_telemetry_with_mode(
    status: Option<&str>,
    client_present: bool,
    aggregation: GpuUsageAggregation,
    query: impl FnOnce() -> Option<String>,
) -> GpuTelemetry {
    let status = status.filter(|value| !value.is_empty()).map(str::to_string);
    let active = status.as_deref() == Some("active");
    if !active || !client_present {
        return GpuTelemetry {
            status,
            client: active && client_present,
            usage_pct: None,
            vram_pct: None,
        };
    }
    let sample = query()
        .map(|output| parse_nvidia_smi_telemetry_with(&output, aggregation))
        .unwrap_or_default();
    GpuTelemetry {
        status,
        client: true,
        usage_pct: sample.usage_pct,
        vram_pct: sample.vram_pct,
    }
}

/// Resolve telemetry with the default probability aggregation.
pub fn gpu_telemetry_with(
    status: Option<&str>,
    client_present: bool,
    query: impl FnOnce() -> Option<String>,
) -> GpuTelemetry {
    gpu_telemetry_with_mode(
        status,
        client_present,
        GpuUsageAggregation::Probability,
        query,
    )
}

fn query_nvidia_smi() -> Option<String> {
    let output = run_bounded("nvidia-smi", &NVIDIA_SMI_ARGS, NVIDIA_SMI_TIMEOUT_MS).ok()?;
    output.success.then_some(output.stdout)
}

fn read_gpu_telemetry(aggregation: GpuUsageAggregation) -> GpuTelemetry {
    let status = read_gpu_status();
    let client = status.as_deref() == Some("active") && nvidia_client_present();
    gpu_telemetry_with_mode(status.as_deref(), client, aggregation, query_nvidia_smi)
}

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

/// Runtime status path of the first NVIDIA display controller under `root`.
pub fn find_gpu_runtime_path_in(root: &str) -> Option<String> {
    for device in list_dir_entries(root) {
        let base = format!("{root}/{device}");
        if read_file_trimmed(format!("{base}/vendor")) != "0x10de" {
            continue;
        }
        // NVIDIA PCI audio functions share vendor 0x10de but are not the GPU.
        if !read_file_trimmed(format!("{base}/class")).starts_with("0x03") {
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

pub struct SystemDomain;

impl Domain for SystemDomain {
    fn name(&self) -> &'static str {
        "system"
    }

    fn members(&self) -> &'static [&'static str] {
        &["gpuColour", "systemUptime", "systemTick", "gpuTelemetry"]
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
            "gpuTelemetry" => {
                let aggregation = match args.first() {
                    None | Some(Value::Null) => GpuUsageAggregation::Probability,
                    Some(Value::String(raw)) => GpuUsageAggregation::parse(raw),
                    Some(_) => {
                        return Err(bad_arg("gpu usage aggregation must be a string or null"));
                    }
                };
                Ok(read_gpu_telemetry(aggregation).to_json())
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
        fs::write(nv.join("class"), "0x030000\n").unwrap();
        fs::write(nv.join("power/runtime_status"), "suspended\n").unwrap();
        let audio = root.join("0000:c4:00.1");
        fs::create_dir_all(audio.join("power")).unwrap();
        fs::write(audio.join("vendor"), "0x10de\n").unwrap();
        fs::write(audio.join("class"), "0x040300\n").unwrap();
        fs::write(audio.join("power/runtime_status"), "active\n").unwrap();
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
        assert!(domain.members().contains(&"gpuTelemetry"));
        assert_eq!(
            domain.call("gpuColour", &[json!(1)]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        for mode in ["busiest", "unknown"] {
            let telemetry = domain.call("gpuTelemetry", &[json!(mode)]).unwrap();
            assert!(telemetry.get("status").is_some());
            assert!(telemetry.get("client").is_some());
            assert!(telemetry.get("usagePct").is_some_and(|value| {
                value.is_null()
                    || value
                        .as_f64()
                        .is_some_and(|pct| (0.0..=100.0).contains(&pct))
            }));
            assert!(telemetry.get("vramPct").is_some_and(|value| {
                value.is_null()
                    || value
                        .as_f64()
                        .is_some_and(|pct| (0.0..=100.0).contains(&pct))
            }));
        }
        assert_eq!(
            domain.call("gpuTelemetry", &[json!(1)]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }

    fn assert_pct(actual: Option<f64>, expected: f64) {
        assert!(
            actual.is_some_and(|value| (value - expected).abs() < 1e-9),
            "expected {expected}, got {actual:?}"
        );
    }

    #[test]
    fn nvidia_smi_parser_combines_engine_busy_probability_and_vram_ratio() {
        let sample = parse_nvidia_smi_telemetry("3, 0, 0, 0, 0, 0, 0, 8188\n");
        assert_pct(sample.usage_pct, 3.0);
        assert_eq!(sample.vram_pct, Some(0.0));

        let single = parse_nvidia_smi_telemetry("50, 0, 0, 0, 0, 0, 0, 8188");
        assert_pct(single.usage_pct, 50.0);
        let pair = parse_nvidia_smi_telemetry("50, 50, 0, 0, 0, 0, 0, 8188");
        assert_pct(pair.usage_pct, 75.0);
        assert_pct(pair.vram_pct, 0.0);
        let all_idle = parse_nvidia_smi_telemetry("0, 0, 0, 0, 0, 0, 0, 8188");
        assert_pct(all_idle.usage_pct, 0.0);

        let encoder = parse_nvidia_smi_telemetry("12, 8, 64, 4, [N/A], 0, 2047, 8188");
        assert_pct(encoder.usage_pct, 100.0 * (1.0 - 0.88 * 0.92 * 0.36 * 0.96));
        assert!(
            encoder
                .vram_pct
                .is_some_and(|value| (value - 25.0).abs() < 0.01)
        );

        let clamped = parse_nvidia_smi_telemetry("100, 250, 0, 0, 0, 0, 0, 0");
        assert_pct(clamped.usage_pct, 100.0);
        let negative = parse_nvidia_smi_telemetry("-20, 50, [N/A], N/A, 0, 0, 0, 0");
        assert_pct(negative.usage_pct, 50.0);

        let missing = parse_nvidia_smi_telemetry("[N/A], [N/A], 250, N/A, [N/A], [N/A], [N/A], 0");
        assert_pct(missing.usage_pct, 100.0);
        assert_eq!(missing.vram_pct, None);
        assert_eq!(parse_nvidia_smi_telemetry(""), GpuSmiSample::default());
        assert_eq!(
            parse_nvidia_smi_telemetry("N/A, N/A, N/A, N/A, N/A, N/A, N/A, N/A"),
            GpuSmiSample::default()
        );

        let busiest_pair = parse_nvidia_smi_telemetry_with(
            "50, 50, 0, 0, 0, 0, 0, 8188",
            GpuUsageAggregation::Busiest,
        );
        assert_pct(busiest_pair.usage_pct, 50.0);
        let busiest = parse_nvidia_smi_telemetry_with(
            "12, 8, 64, 4, [N/A], 0, 2047, 8188",
            GpuUsageAggregation::Busiest,
        );
        assert_pct(busiest.usage_pct, 64.0);
        assert!(
            busiest
                .vram_pct
                .is_some_and(|value| (value - 25.0).abs() < 0.01)
        );
        let busiest_clamped = parse_nvidia_smi_telemetry_with(
            "-20, 250, [N/A], N/A, 0, 0, 0, 0",
            GpuUsageAggregation::Busiest,
        );
        assert_pct(busiest_clamped.usage_pct, 100.0);
        assert_eq!(
            parse_nvidia_smi_telemetry_with(
                "N/A, N/A, N/A, N/A, N/A, N/A, N/A, N/A",
                GpuUsageAggregation::Busiest,
            ),
            GpuSmiSample::default()
        );
        assert_eq!(
            GpuUsageAggregation::parse("busiest"),
            GpuUsageAggregation::Busiest
        );
        assert_eq!(
            GpuUsageAggregation::parse("probability"),
            GpuUsageAggregation::Probability
        );
        assert_eq!(
            GpuUsageAggregation::parse("unexpected"),
            GpuUsageAggregation::Probability
        );
        assert_eq!(GpuUsageAggregation::default().as_str(), "probability");
        assert_eq!(GpuUsageAggregation::Busiest.as_str(), "busiest");
    }

    #[test]
    fn gpu_telemetry_mode_selects_formula_and_unknown_falls_back() {
        let probability = gpu_telemetry_with_mode(
            Some("active"),
            true,
            GpuUsageAggregation::Probability,
            || Some("50, 50, 0, 0, 0, 0, 0, 8188".to_string()),
        );
        assert_pct(probability.usage_pct, 75.0);
        let busiest =
            gpu_telemetry_with_mode(Some("active"), true, GpuUsageAggregation::Busiest, || {
                Some("50, 50, 0, 0, 0, 0, 0, 8188".to_string())
            });
        assert_pct(busiest.usage_pct, 50.0);
        let fallback = gpu_telemetry_with_mode(
            Some("active"),
            true,
            GpuUsageAggregation::parse("nonsense"),
            || Some("50, 50, 0, 0, 0, 0, 0, 8188".to_string()),
        );
        assert_pct(fallback.usage_pct, 75.0);
    }

    #[test]
    fn gpu_telemetry_skips_queries_unless_active_with_external_client() {
        let mut queried = false;
        let suspended = gpu_telemetry_with(Some("suspended"), true, || {
            queried = true;
            Some("50, 10, 0, 0, 0, 0, 2048, 8192".to_string())
        });
        assert!(!queried, "suspended GPU must not spawn nvidia-smi");
        assert_eq!(suspended.status.as_deref(), Some("suspended"));
        assert!(!suspended.client);
        assert_eq!(suspended.usage_pct, None);
        assert_eq!(suspended.vram_pct, None);

        let mut queried = false;
        let resuming = gpu_telemetry_with(Some("resuming"), true, || {
            queried = true;
            Some("50, 0, 0, 0, 0, 0, 0, 8192".to_string())
        });
        assert!(!queried, "resuming GPU must not spark a query");
        assert_eq!(resuming.status.as_deref(), Some("resuming"));

        let mut queried = false;
        let no_client = gpu_telemetry_with(Some("active"), false, || {
            queried = true;
            Some("50, 0, 0, 0, 0, 0, 0, 8192".to_string())
        });
        assert!(!queried, "active GPU without a client must not be sampled");
        assert_eq!(no_client.status.as_deref(), Some("active"));
        assert!(!no_client.client);
        assert_eq!(no_client.usage_pct, None);

        let mut queried = false;
        let none = gpu_telemetry_with(None, true, || {
            queried = true;
            Some("50, 0, 0, 0, 0, 0, 0, 8192".to_string())
        });
        assert!(!queried, "no NVIDIA device must not spawn nvidia-smi");
        assert_eq!(none, GpuTelemetry::default());

        let mut calls = 0u32;
        let active = gpu_telemetry_with(Some("active"), true, || {
            calls += 1;
            Some("20, 5, 0, 0, 0, 0, 1024, 8192".to_string())
        });
        assert_eq!(calls, 1);
        assert_eq!(active.status.as_deref(), Some("active"));
        assert!(active.client);
        assert_pct(active.usage_pct, 24.0);
        assert_eq!(active.vram_pct, Some(12.5));
        let json = active.to_json();
        assert_eq!(json.get("usagePct").and_then(Value::as_f64), Some(24.0));
        assert_eq!(json.get("vramPct").and_then(Value::as_f64), Some(12.5));
        assert_eq!(json.get("client").and_then(Value::as_bool), Some(true));
    }

    #[test]
    fn nvidia_client_detection_uses_proc_clients_or_fd_links_without_device_reads() {
        assert!(nvidia_clients_text_has_clients("pid 123 gpu 0\n"));
        assert!(!nvidia_clients_text_has_clients("  \n"));
        assert!(is_nvidia_device_link("/dev/nvidia0"));
        assert!(is_nvidia_device_link("/dev/nvidiactl"));
        assert!(is_nvidia_device_link("/dev/nvidia-caps/nvidia-cap2"));
        assert!(!is_nvidia_device_link("/dev/dri/renderD128"));

        let root = fixture_root();
        let clients = root.join("clients");
        assert_eq!(nvidia_clients_file_present_at(&clients), None);
        fs::write(&clients, "").unwrap();
        assert_eq!(nvidia_clients_file_present_at(&clients), Some(false));
        fs::write(&clients, "client 0\n").unwrap();
        assert_eq!(nvidia_clients_file_present_at(&clients), Some(true));

        let proc_root = root.join("proc");
        let pid = proc_root.join("4321");
        fs::create_dir_all(pid.join("fd")).unwrap();
        assert!(!proc_fd_has_nvidia_client(&proc_root, None));
        std::os::unix::fs::symlink("/dev/dri/renderD128", pid.join("fd/3")).unwrap();
        assert!(!proc_fd_has_nvidia_client(&proc_root, None));
        std::os::unix::fs::symlink("/dev/nvidia0", pid.join("fd/4")).unwrap();
        assert!(proc_fd_has_nvidia_client(&proc_root, None));
        assert!(
            !proc_fd_has_nvidia_client(&proc_root, Some(4321)),
            "own process descriptors are excluded"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
