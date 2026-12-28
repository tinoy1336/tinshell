//! CPU, temperature and memory domain.

use serde_json::{Value, json};
use tinshell_ipc::applets::AppletError;

use super::fs::{list_dir_entries, read_file_trimmed};
use super::{Domain, bad_arg, unknown};

/// Aggregate idle and total jiffy totals from `/proc/stat`.
pub fn parse_cpu_stats(data: &str) -> (u64, u64) {
    let mut total_idle = 0u64;
    let mut total_busy = 0u64;
    for line in data.lines() {
        if !line.starts_with("cpu") || line.starts_with("cpu ") {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        let field = |index: usize| -> u64 {
            cols.get(index)
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let user = field(1);
        let nice = field(2);
        let system = field(3);
        let idle = field(4);
        let iowait = field(5);
        let irq = field(6);
        let softirq = field(7);
        let steal = field(8);
        total_idle += idle + iowait;
        total_busy += user + nice + system + irq + softirq + steal;
    }
    (total_idle, total_idle + total_busy)
}

/// Utilization percentage between two samples, rounding to whole percent.
pub fn cpu_utilization_between(
    prev_idle: u64,
    prev_total: u64,
    curr_idle: u64,
    curr_total: u64,
) -> i64 {
    let idle_delta = curr_idle.saturating_sub(prev_idle) as f64;
    let total_delta = curr_total.saturating_sub(prev_total) as f64;
    if total_delta == 0.0 {
        return 0;
    }
    ((1.0 - idle_delta / total_delta) * 100.0).round() as i64
}

/// Total and available memory in kB from `/proc/meminfo`.
pub fn parse_meminfo(data: &str) -> (u64, u64) {
    let mut total = 0u64;
    let mut available = 0u64;
    for line in data.lines() {
        let Some(digits) = first_digits(line) else {
            continue;
        };
        let value = digits.parse::<u64>().unwrap_or(0);
        if line.starts_with("MemTotal:") {
            total = value;
        } else if line.starts_with("MemAvailable:") {
            available = value;
        }
        if total > 0 && available > 0 {
            break;
        }
    }
    (total, available)
}

fn first_digits(line: &str) -> Option<&str> {
    let start = line.find(|c: char| c.is_ascii_digit())?;
    let end = line[start..]
        .find(|c: char| !c.is_ascii_digit())
        .map(|offset| start + offset)
        .unwrap_or(line.len());
    Some(&line[start..end])
}

/// Memory utilization percentage from the two kB totals.
pub fn ram_utilization_from(total: u64, available: u64) -> i64 {
    if total == 0 {
        return 0;
    }
    ((1.0 - available as f64 / total as f64) * 100.0).round() as i64
}

/// A millidegree reading converted to degrees Celsius.
pub fn parse_temperature(raw: &str) -> Option<f64> {
    let value = raw.trim().parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(value / 1000.0)
}

/// Locate a CPU temperature input under a hwmon class directory.
pub fn find_cpu_temp_in(root: &str) -> Option<String> {
    for dir in list_dir_entries(root) {
        let name = read_file_trimmed(format!("{root}/{dir}/name"));
        if name == "k10temp" || name == "coretemp" || name == "cpu_thermal" {
            for file in list_dir_entries(format!("{root}/{dir}")) {
                if file.starts_with("temp") && file.ends_with("_input") {
                    return Some(format!("{root}/{dir}/{file}"));
                }
            }
        }
    }
    None
}

fn read_meminfo() -> (u64, u64) {
    let data = read_file_trimmed("/proc/meminfo");
    parse_meminfo(&data)
}

fn read_cpu_temperature() -> Option<f64> {
    let path = find_cpu_temp_in("/sys/class/hwmon")?;
    parse_temperature(&read_file_trimmed(path))
}

#[derive(Debug, Default)]
pub struct CpuDomain {
    previous: Option<(u64, u64)>,
    last: i64,
}

impl CpuDomain {
    /// Utilization since the previous call; the first call seeds the baseline.
    fn sample_utilization(&mut self, data: &str) -> i64 {
        let (idle, total) = parse_cpu_stats(data);
        if total == 0 {
            return self.last;
        }
        let value = match self.previous {
            Some((prev_idle, prev_total)) if total > prev_total => {
                self.previous = Some((idle, total));
                cpu_utilization_between(prev_idle, prev_total, idle, total)
            }
            Some((_, prev_total)) if total == prev_total => return self.last,
            _ => {
                self.previous = Some((idle, total));
                0
            }
        };
        self.last = value;
        value
    }
}

impl Domain for CpuDomain {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn members(&self) -> &'static [&'static str] {
        &["cpuUtilization", "cpuTemperature", "ramUtilization"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("cpu", member);
        }
        if let Some(first) = args.first()
            && !first.is_null()
            && first.as_f64().is_none()
        {
            return Err(bad_arg("poll interval must be a number"));
        }
        match member {
            "cpuUtilization" => {
                let data = read_file_trimmed("/proc/stat");
                Ok(json!(self.sample_utilization(&data)))
            }
            "cpuTemperature" => Ok(match read_cpu_temperature() {
                Some(value) => json!(value),
                None => Value::Null,
            }),
            "ramUtilization" => {
                let (total, available) = read_meminfo();
                Ok(json!(ram_utilization_from(total, available)))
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
        let root = std::env::temp_dir().join(format!("tinshell-cpu-{}-{n}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn parses_cpu_lines_and_ignores_aggregate() {
        let data =
            "cpu  1 2 3 4 5 6 7 8 9\ncpu0 10 20 30 40 50 60 70 80 90\ncpu1 1 1 1 1 1 1 1 1 1\n";
        let (idle, total) = parse_cpu_stats(data);
        assert_eq!(idle, 40 + 50 + 1 + 1);
        assert_eq!(total, 92 + 270 + 6);
    }

    #[test]
    fn utilization_rounds_and_handles_zero_delta() {
        assert_eq!(cpu_utilization_between(0, 0, 50, 100), 50);
        assert_eq!(cpu_utilization_between(50, 100, 50, 100), 0);
        assert_eq!(cpu_utilization_between(10, 100, 25, 200), 85);
    }

    #[test]
    fn utilization_uses_interval_between_consecutive_samples() {
        let mut domain = CpuDomain::default();
        assert_eq!(
            domain.sample_utilization("cpu0 900 0 0 100 0 0 0 0\n"),
            0,
            "first sample seeds the baseline instead of reporting since-boot load"
        );
        assert_eq!(
            domain.sample_utilization("cpu0 950 0 0 150 0 0 0 0\n"),
            50,
            "50 busy and 50 idle jiffies report 50 percent"
        );
        assert_eq!(
            domain.sample_utilization("cpu0 1040 0 0 160 0 0 0 0\n"),
            90,
            "90 busy and 10 idle jiffies report 90 percent"
        );
        assert_eq!(
            domain.sample_utilization("cpu0 1040 0 0 160 0 0 0 0\n"),
            90,
            "a repeated sample keeps the last utilization"
        );
        assert_eq!(
            domain.sample_utilization("cpu0 10 0 0 90 0 0 0 0\n"),
            0,
            "a reset counter seeds a new baseline"
        );
    }

    #[test]
    fn parses_meminfo_and_ram_utilization() {
        let data = "MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    4000000 kB\n";
        let (total, available) = parse_meminfo(data);
        assert_eq!((total, available), (16_000_000, 4_000_000));
        assert_eq!(ram_utilization_from(total, available), 75);
        assert_eq!(ram_utilization_from(0, 0), 0);
    }

    #[test]
    fn finds_cpu_hwmon_temperature_fixture() {
        let root = fixture_root();
        let hw = root.join("hwmon0");
        fs::create_dir_all(&hw).unwrap();
        fs::write(hw.join("name"), "k10temp\n").unwrap();
        fs::write(hw.join("temp1_input"), "42500\n").unwrap();
        let path = find_cpu_temp_in(root.to_str().unwrap()).unwrap();
        assert!(path.ends_with("hwmon0/temp1_input"));
        assert_eq!(parse_temperature("42500"), Some(42.5));
        assert_eq!(parse_temperature("x"), None);

        let other = root.join("hwmon1");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("name"), "amdgpu\n").unwrap();
        fs::write(other.join("temp1_input"), "50000\n").unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn domain_reads_live_stats_and_rejects_bad_interval() {
        let mut domain = CpuDomain::default();
        let cpu = domain.call("cpuUtilization", &[json!(3000)]).unwrap();
        let value = cpu.as_i64().unwrap();
        assert!((0..=100).contains(&value));
        let ram = domain
            .call("ramUtilization", &[])
            .unwrap()
            .as_i64()
            .unwrap();
        assert!((0..=100).contains(&ram));
        assert!(matches!(
            domain.call("cpuTemperature", &[]).unwrap(),
            Value::Number(_) | Value::Null
        ));
        assert_eq!(
            domain
                .call("cpuUtilization", &[json!("bad")])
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
