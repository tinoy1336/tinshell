//! Battery state and machine-level intent stores.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::{read_file_trimmed, write_file_with_fallback};
use super::{Domain, unknown};

pub const CHARGE_CAP_FILE: &str = "/var/lib/tinshell/charge-cap";
pub const PLUGGED_SINCE_FILE: &str = "/var/lib/tinshell/plugged-since";
pub const CHARGE_THRESHOLD_KEY: &str = "chargeThreshold";
pub const PLUGGED_SINCE_KEY: &str = "pluggedSince";

const BAT0_ROOT: &str = "/sys/class/power_supply/BAT0";

/// Battery reading from BAT0 sysfs.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryState {
    pub percentage: f64,
    pub wattage: Option<f64>,
    pub status: String,
}

impl BatteryState {
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("percentage".to_string(), number_value(self.percentage));
        object.insert(
            "wattage".to_string(),
            match self.wattage {
                Some(value) => number_value(value),
                None => Value::Null,
            },
        );
        object.insert("status".to_string(), Value::String(self.status.clone()));
        Value::Object(object)
    }
}

/// Default reading before a first successful poll.
pub fn seed_battery_state() -> BatteryState {
    BatteryState {
        percentage: 100.0,
        wattage: None,
        status: "Unknown".to_string(),
    }
}

/// Path of a machine-level store; `TINSHELL_VAR_DIR` overrides the directory.
fn machine_path(file: &str) -> String {
    let dir = env::var("TINSHELL_VAR_DIR").unwrap_or_else(|_| "/var/lib/tinshell".to_string());
    format!("{}/{file}", dir.trim_end_matches('/'))
}

/// Value as JSON preserving integer spelling for whole numbers.
pub fn number_value(value: f64) -> Value {
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

/// Whether a charge limit is a percentage of the pack.
pub fn valid_percentage(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|number| number.is_finite() && (0.0..=100.0).contains(&number))
}

/// Whether a counter stamp is an epoch-seconds number.
pub fn valid_stamp(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|number| number.is_finite() && number >= 0.0)
}

/// Read one accepted number from a machine store document.
pub fn parse_machine_number(raw: &str, key: &str, valid: impl Fn(&Value) -> bool) -> Option<f64> {
    let Value::Object(object) = serde_json::from_str::<Value>(raw).ok()? else {
        return None;
    };
    let value = object.get(key)?;
    valid(value).then(|| value.as_f64()).flatten()
}

/// Read the recorded value from an explicit store file.
pub fn read_machine_number(
    path: impl AsRef<Path>,
    key: &str,
    valid: impl Fn(&Value) -> bool,
) -> Option<f64> {
    let raw = fs::read_to_string(path).ok()?;
    parse_machine_number(&raw, key, valid)
}

/// Serialized machine store document.
pub fn machine_document(key: &str, value: f64) -> String {
    let mut object = Map::new();
    object.insert("version".to_string(), Value::from(1));
    object.insert(key.to_string(), number_value(value));
    let mut text = serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_default();
    text.push('\n');
    text
}

/// Write a machine store document through direct write or scoped sudo tee.
pub fn write_machine_number(path: &str, key: &str, value: f64) -> bool {
    write_file_with_fallback(path, &machine_document(key, value))
}

/// Human-readable store dump line.
pub fn dump_machine_number(path: &str, key: &str, value: Option<f64>) -> String {
    let shown = match value {
        Some(number) if number.fract() == 0.0 => format!("{}", number as i64),
        Some(number) => format!("{number}"),
        None => "(unset)".to_string(),
    };
    format!("{path}\n{key}={shown}")
}

/// Colour bucket for a battery percentage.
pub fn battery_colour(percentage: f64, low: Option<f64>, warn: Option<f64>) -> &'static str {
    if low.is_some_and(|threshold| percentage <= threshold) {
        return "red";
    }
    if warn.is_some_and(|threshold| percentage <= threshold) {
        return "yellow";
    }
    "green"
}

/// Whether a sysfs status means AC present with the pack neither filling nor draining.
pub fn is_plugged_idle(status: &str) -> bool {
    status == "Full" || status == "Not charging"
}

/// Charger state a sysfs status reports.
pub fn battery_ac_state(status: &str) -> Option<&'static str> {
    if status == "Charging" {
        return Some("charging");
    }
    if is_plugged_idle(status) {
        return Some("plugged");
    }
    if status == "Discharging" {
        return Some("unplugged");
    }
    None
}

/// Parse a leading base-10 integer, matching JavaScript `parseInt`.
pub fn parse_js_int(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let end = trimmed
        .char_indices()
        .find(|(index, ch)| !(ch.is_ascii_digit() || (*index == 0 && (*ch == '-' || *ch == '+'))))
        .map(|(index, _)| index)
        .unwrap_or(trimmed.len());
    trimmed[..end].parse::<i64>().ok()
}

fn parse_js_float(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    let end = trimmed
        .char_indices()
        .find(|(_, ch)| !(ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E')))
        .map(|(index, _)| index)
        .unwrap_or(trimmed.len());
    let value = trimmed[..end].parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

/// Parse cap, power and status contents into one reading.
pub fn parse_battery_files(capacity: &str, power_now: &str, status: &str) -> Option<BatteryState> {
    let pct = parse_js_int(capacity)?;
    let status_text = if status.trim().is_empty() {
        "Unknown".to_string()
    } else {
        status.trim().to_string()
    };
    let micro_watts = parse_js_float(power_now);
    let wattage = match micro_watts {
        None => None,
        Some(_) if is_plugged_idle(&status_text) => Some(0.0),
        Some(uw) => Some(uw / 1_000_000.0),
    };
    Some(BatteryState {
        percentage: (pct as f64).clamp(0.0, 100.0),
        wattage,
        status: status_text,
    })
}

/// Read one battery root directory.
pub fn read_battery_state_in(root: &str) -> Option<BatteryState> {
    let capacity = read_file_trimmed(format!("{root}/capacity"));
    let power_now = read_file_trimmed(format!("{root}/power_now"));
    let status = read_file_trimmed(format!("{root}/status"));
    parse_battery_files(&capacity, &power_now, &status)
}

fn charge_store_get(key: &str) -> Option<f64> {
    if key != CHARGE_THRESHOLD_KEY {
        return None;
    }
    read_machine_number(machine_path("charge-cap"), key, valid_percentage)
}

fn plugged_store_get(key: &str) -> Option<f64> {
    if key != PLUGGED_SINCE_KEY {
        return None;
    }
    read_machine_number(machine_path("plugged-since"), key, valid_stamp)
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

fn arg_str(args: &[Value], index: usize) -> Result<&str, AppletError> {
    args.get(index)
        .and_then(Value::as_str)
        .ok_or_else(|| bad_arg(&format!("argument {index} must be a string")))
}

pub struct BatteryDomain;

impl Domain for BatteryDomain {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "batteryColour",
            "chargeThresholdStore.path",
            "chargeThresholdStore.get",
            "chargeThresholdStore.ready",
            "chargeThresholdStore.set",
            "chargeThresholdStore.reload",
            "chargeThresholdStore.dump",
            "pluggedSinceStore.path",
            "pluggedSinceStore.get",
            "pluggedSinceStore.ready",
            "pluggedSinceStore.set",
            "pluggedSinceStore.reload",
            "pluggedSinceStore.dump",
            "batteryState",
        ]
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("battery", member);
        }
        match member {
            "batteryColour" => {
                let percentage = args
                    .first()
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_arg("batteryColour expects a percentage"))?;
                let thresholds: BTreeMap<String, f64> = args
                    .get(1)
                    .and_then(Value::as_object)
                    .map(|object| {
                        object
                            .iter()
                            .filter_map(|(key, value)| {
                                value.as_f64().map(|number| (key.clone(), number))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let low = thresholds.get("batteryLow").copied();
                let warn = thresholds.get("batteryWarn").copied();
                Ok(json!(battery_colour(percentage, low, warn)))
            }
            "chargeThresholdStore.path" => Ok(json!(machine_path("charge-cap"))),
            "chargeThresholdStore.get" => {
                let key = arg_str(args, 0)?;
                Ok(match charge_store_get(key) {
                    Some(value) => number_value(value),
                    None => Value::Null,
                })
            }
            "chargeThresholdStore.ready" => Ok(json!(true)),
            "chargeThresholdStore.set" => {
                let key = arg_str(args, 0)?;
                let Some(value) = args.get(1) else {
                    return Err(bad_arg("set expects a value"));
                };
                if key != CHARGE_THRESHOLD_KEY || !valid_percentage(value) {
                    return Ok(json!(false));
                }
                let number = value.as_f64().unwrap_or(0.0);
                let _ = write_machine_number(&machine_path("charge-cap"), key, number);
                Ok(json!(true))
            }
            "chargeThresholdStore.reload" => Ok(Value::Null),
            "chargeThresholdStore.dump" => {
                let key = CHARGE_THRESHOLD_KEY;
                let path = machine_path("charge-cap");
                Ok(json!(dump_machine_number(
                    &path,
                    key,
                    charge_store_get(key)
                )))
            }
            "pluggedSinceStore.path" => Ok(json!(machine_path("plugged-since"))),
            "pluggedSinceStore.get" => {
                let key = arg_str(args, 0)?;
                Ok(match plugged_store_get(key) {
                    Some(value) => number_value(value),
                    None => Value::Null,
                })
            }
            "pluggedSinceStore.ready" => Ok(json!(true)),
            "pluggedSinceStore.set" => {
                let key = arg_str(args, 0)?;
                let Some(value) = args.get(1) else {
                    return Err(bad_arg("set expects a value"));
                };
                if key != PLUGGED_SINCE_KEY || !valid_stamp(value) {
                    return Ok(json!(false));
                }
                let number = value.as_f64().unwrap_or(0.0);
                let _ = write_machine_number(&machine_path("plugged-since"), key, number);
                Ok(json!(true))
            }
            "pluggedSinceStore.reload" => Ok(Value::Null),
            "pluggedSinceStore.dump" => {
                let key = PLUGGED_SINCE_KEY;
                let path = machine_path("plugged-since");
                Ok(json!(dump_machine_number(
                    &path,
                    key,
                    plugged_store_get(key)
                )))
            }
            "batteryState" => {
                if let Some(first) = args.first()
                    && !first.is_null()
                    && first.as_f64().is_none()
                {
                    return Err(bad_arg("poll interval must be a number"));
                }
                let state = read_battery_state_in(BAT0_ROOT).unwrap_or_else(seed_battery_state);
                Ok(state.to_json())
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_file() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tinshell-battery-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join("store.json")
    }

    #[test]
    fn colour_thresholds_are_inclusive_at_each_boundary() {
        assert_eq!(battery_colour(15.0, Some(15.0), Some(30.0)), "red");
        assert_eq!(battery_colour(15.1, Some(15.0), Some(30.0)), "yellow");
        assert_eq!(battery_colour(30.0, Some(15.0), Some(30.0)), "yellow");
        assert_eq!(battery_colour(30.1, Some(15.0), Some(30.0)), "green");
        assert_eq!(battery_colour(50.0, None, None), "green");
    }

    #[test]
    fn status_vocabulary_maps_charger_states() {
        assert!(is_plugged_idle("Full"));
        assert!(is_plugged_idle("Not charging"));
        assert!(!is_plugged_idle("Charging"));
        assert_eq!(battery_ac_state("Charging"), Some("charging"));
        assert_eq!(battery_ac_state("Full"), Some("plugged"));
        assert_eq!(battery_ac_state("Not charging"), Some("plugged"));
        assert_eq!(battery_ac_state("Discharging"), Some("unplugged"));
        assert_eq!(battery_ac_state("Unknown"), None);
    }

    #[test]
    fn parses_battery_files_and_idle_wattage() {
        let charging = parse_battery_files("85\n", "12345678\n", "Charging\n").expect("reading");
        assert_eq!(charging.percentage, 85.0);
        assert!(charging.wattage.is_some());
        assert!((charging.wattage.unwrap() - 12.345678).abs() < 1e-9);
        assert_eq!(charging.status, "Charging");

        let idle = parse_battery_files("100", "12345678", "Full").unwrap();
        assert_eq!(idle.wattage, Some(0.0));
        let missing_power = parse_battery_files("40", "", "").unwrap();
        assert_eq!(missing_power.wattage, None);
        assert_eq!(missing_power.status, "Unknown");
        assert!(parse_battery_files("x", "10", "Full").is_none());
        let clamped = parse_battery_files("150", "0", "Discharging").unwrap();
        assert_eq!(clamped.percentage, 100.0);
    }

    #[test]
    fn machine_store_validates_reads_writes_and_dumps() {
        let path = temp_file();
        let text = machine_document(CHARGE_THRESHOLD_KEY, 80.0);
        assert_eq!(text, "{\n  \"version\": 1,\n  \"chargeThreshold\": 80\n}\n");
        fs::write(&path, &text).unwrap();
        assert_eq!(
            read_machine_number(&path, CHARGE_THRESHOLD_KEY, valid_percentage),
            Some(80.0)
        );
        assert_eq!(read_machine_number(&path, "other", valid_percentage), None);
        fs::write(&path, "{\"version\":1,\"chargeThreshold\":101}").unwrap();
        assert_eq!(
            read_machine_number(&path, CHARGE_THRESHOLD_KEY, valid_percentage),
            None
        );
        fs::write(&path, "{broken").unwrap();
        assert_eq!(
            read_machine_number(&path, CHARGE_THRESHOLD_KEY, valid_percentage),
            None
        );
        assert!(valid_percentage(&json!(0)));
        assert!(valid_percentage(&json!(100)));
        assert!(!valid_percentage(&json!(100.1)));
        assert!(!valid_percentage(&json!("80")));
        assert!(valid_stamp(&json!(0)));
        assert!(valid_stamp(&json!(1_700_000_000)));
        assert!(!valid_stamp(&json!(-1)));
        assert_eq!(
            dump_machine_number("/tmp/sample", CHARGE_THRESHOLD_KEY, Some(80.0)),
            "/tmp/sample\nchargeThreshold=80"
        );
        assert_eq!(
            dump_machine_number("/tmp/sample", CHARGE_THRESHOLD_KEY, None),
            "/tmp/sample\nchargeThreshold=(unset)"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn domain_answers_colour_path_and_rejects_bad_args() {
        let mut domain = BatteryDomain;
        assert_eq!(
            domain
                .call(
                    "batteryColour",
                    &[json!(25), json!({"batteryLow": 15, "batteryWarn": 30})]
                )
                .unwrap(),
            json!("yellow")
        );
        let path = domain.call("chargeThresholdStore.path", &[]).unwrap();
        assert!(path.as_str().unwrap().ends_with("charge-cap"));
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        assert_eq!(
            domain.call("batteryColour", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain
                .call("chargeThresholdStore.get", &[])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
    }
}
