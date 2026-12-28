//! Battery state and machine-level intent stores.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tinshell_ipc::applets::AppletError;

use super::fs::{read_file_trimmed, write_file_with_fallback};
use super::{Domain, DomainEvent, bad_arg, unknown};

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
    pub ac_online: Option<bool>,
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
        object.insert(
            "acOnline".to_string(),
            match self.ac_online {
                Some(value) => Value::Bool(value),
                None => Value::Null,
            },
        );
        Value::Object(object)
    }
}

/// Default reading before a first successful poll.
pub fn seed_battery_state() -> BatteryState {
    BatteryState {
        percentage: 100.0,
        wattage: None,
        status: "Unknown".to_string(),
        ac_online: None,
    }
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
        ac_online: None,
    })
}

/// True when the AC adapter is online while the pack reports Discharging.
pub fn ac_connected_while_discharging(ac_online: Option<bool>, status: &str) -> bool {
    ac_online == Some(true) && status.eq_ignore_ascii_case("Discharging")
}

/// Read the AC adapter online state from one power_supply directory tree.
pub fn read_ac_online_in(root: &Path) -> Option<bool> {
    let entries = fs::read_dir(root).ok()?;
    let mut result = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = read_file_trimmed(path.join("type"));
        if !kind.eq_ignore_ascii_case("Mains") {
            continue;
        }
        let online = match read_file_trimmed(path.join("online")).as_str() {
            "1" => true,
            "0" => false,
            _ => continue,
        };
        if online {
            return Some(true);
        }
        result = Some(false);
    }
    result
}

/// Read one battery root directory.
pub fn read_battery_state_in(root: &str) -> Option<BatteryState> {
    let capacity = read_file_trimmed(format!("{root}/capacity"));
    let power_now = read_file_trimmed(format!("{root}/power_now"));
    let status = read_file_trimmed(format!("{root}/status"));
    let mut state = parse_battery_files(&capacity, &power_now, &status)?;
    if let Some(parent) = Path::new(root).parent() {
        state.ac_online = read_ac_online_in(parent);
    }
    Some(state)
}

fn arg_str(args: &[Value], index: usize) -> Result<&str, AppletError> {
    args.get(index)
        .and_then(Value::as_str)
        .ok_or_else(|| bad_arg(&format!("argument {index} must be a string")))
}

fn machine_value_json(path: &Path, key: &str, valid: fn(&Value) -> bool) -> Value {
    match read_machine_number(path, key, valid) {
        Some(value) => number_value(value),
        None => Value::Null,
    }
}

struct MachineStore {
    path: PathBuf,
    member: &'static str,
    key: &'static str,
    valid: fn(&Value) -> bool,
    value: Option<f64>,
    ready: bool,
    writes_in_flight: u32,
    ignore_until: Option<Instant>,
    verify_at: Option<Instant>,
    watch: Option<super::events::DbusWatch>,
    wake: Option<super::events::WakeFlag>,
}

impl MachineStore {
    fn new(
        path: PathBuf,
        member: &'static str,
        key: &'static str,
        valid: fn(&Value) -> bool,
    ) -> Self {
        let value = read_machine_number(&path, key, valid);
        Self {
            path,
            member,
            key,
            valid,
            value,
            ready: true,
            writes_in_flight: 0,
            ignore_until: None,
            verify_at: None,
            watch: None,
            wake: None,
        }
    }

    fn ensure_watch(&mut self) {
        if self.watch.is_some() {
            return;
        }
        let key = self.key;
        let valid = self.valid;
        let wake = self.wake.clone();
        self.watch = super::events::spawn_file_watch(
            self.path.clone(),
            self.member,
            Duration::from_millis(120),
            move |path| machine_value_json(path, key, valid),
            wake,
        );
    }

    fn observe_value(&mut self, value: Option<f64>) -> Option<DomainEvent> {
        if value == self.value {
            return None;
        }
        self.value = value;
        Some(DomainEvent::new(
            self.member,
            json!({
                "key": self.key,
                "value": self.value.map(number_value).unwrap_or(Value::Null),
            }),
        ))
    }

    fn take_events(&mut self, now: Instant) -> Vec<DomainEvent> {
        self.ensure_watch();
        let mut events = Vec::new();
        let drained = self
            .watch
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default();
        for event in drained {
            if self.ignore_until.is_some_and(|until| now < until) {
                continue;
            }
            let value = event.value.as_f64();
            if let Some(change) = self.observe_value(value) {
                events.push(change);
            }
        }
        if let Some(deadline) = self.verify_at
            && now >= deadline
        {
            self.verify_at = None;
            self.ignore_until = None;
            if self.writes_in_flight == 0 {
                let disk = read_machine_number(&self.path, self.key, self.valid);
                if let Some(change) = self.observe_value(disk) {
                    events.push(change);
                }
            }
        }
        events
    }

    fn set(&mut self, value: f64) {
        self.value = Some(value);
        self.writes_in_flight = self.writes_in_flight.saturating_add(1);
        // File events can land mid-write; ignore them during the settle window
        // and re-read after it so an external settled write is still adopted.
        let guard = Instant::now() + Duration::from_millis(600);
        self.ignore_until = Some(guard);
        self.verify_at = Some(guard);
        let _ = write_machine_number(&self.path.to_string_lossy(), self.key, value);
        self.writes_in_flight = self.writes_in_flight.saturating_sub(1);
    }

    fn reload(&mut self) {
        self.value = read_machine_number(&self.path, self.key, self.valid);
        self.ignore_until = None;
        self.verify_at = None;
    }

    fn dump(&self) -> String {
        dump_machine_number(&self.path.to_string_lossy(), self.key, self.value)
    }
}

struct BatteryStateInner {
    charge: MachineStore,
    plugged: MachineStore,
}

impl BatteryStateInner {
    fn new(dir: PathBuf, wake: Option<super::events::WakeFlag>) -> Self {
        let mut charge = MachineStore::new(
            dir.join("charge-cap"),
            "chargeThresholdStore.changed",
            CHARGE_THRESHOLD_KEY,
            valid_percentage,
        );
        charge.wake = wake.clone();
        let mut plugged = MachineStore::new(
            dir.join("plugged-since"),
            "pluggedSinceStore.changed",
            PLUGGED_SINCE_KEY,
            valid_stamp,
        );
        plugged.wake = wake;
        Self { charge, plugged }
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.charge.wake = Some(wake.clone());
        self.plugged.wake = Some(wake);
    }
}

fn default_machine_dir() -> PathBuf {
    PathBuf::from(env::var("TINSHELL_VAR_DIR").unwrap_or_else(|_| "/var/lib/tinshell".to_string()))
}

#[derive(Default)]
pub struct BatteryDomain {
    inner: Option<BatteryStateInner>,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const BatteryDomain: BatteryDomain = BatteryDomain {
    inner: None,
    wake: None,
};

impl BatteryDomain {
    /// Build a domain whose machine stores live under `dir`.
    pub fn with_machine_dir(dir: PathBuf) -> Self {
        Self {
            inner: Some(BatteryStateInner::new(dir, None)),
            wake: None,
        }
    }

    fn state(&mut self) -> &mut BatteryStateInner {
        let wake = self.wake.clone();
        let dir = default_machine_dir();
        self.inner
            .get_or_insert_with(|| BatteryStateInner::new(dir, wake))
    }
}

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

    fn take_events(&mut self) -> Vec<DomainEvent> {
        let now = Instant::now();
        let state = self.state();
        let mut events = state.charge.take_events(now);
        events.extend(state.plugged.take_events(now));
        events
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake.clone());
        if let Some(inner) = &mut self.inner {
            inner.attach_wake(wake);
        }
    }

    fn needs_poll(&self) -> bool {
        self.inner.as_ref().is_some_and(|state| {
            state.charge.verify_at.is_some() || state.plugged.verify_at.is_some()
        })
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("battery", member);
        }
        if let Some(result) = self.call_charge_store(member, args) {
            return result;
        }
        if let Some(result) = self.call_plugged_store(member, args) {
            return result;
        }
        match member {
            "batteryColour" => battery_colour_member(args),
            "batteryState" => battery_state_member(args),
            _ => unreachable!(),
        }
    }
}

fn battery_colour_member(args: &[Value]) -> Result<Value, AppletError> {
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
                .filter_map(|(key, value)| value.as_f64().map(|number| (key.clone(), number)))
                .collect()
        })
        .unwrap_or_default();
    let low = thresholds.get("batteryLow").copied();
    let warn = thresholds.get("batteryWarn").copied();
    Ok(json!(battery_colour(percentage, low, warn)))
}

fn battery_state_member(args: &[Value]) -> Result<Value, AppletError> {
    if let Some(first) = args.first()
        && !first.is_null()
        && first.as_f64().is_none()
    {
        return Err(bad_arg("poll interval must be a number"));
    }
    let state = read_battery_state_in(BAT0_ROOT).unwrap_or_else(seed_battery_state);
    Ok(state.to_json())
}

impl BatteryDomain {
    fn call_charge_store(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Option<Result<Value, AppletError>> {
        Some(match member {
            "chargeThresholdStore.path" => Ok(json!(self.state().charge.path.to_string_lossy())),
            "chargeThresholdStore.get" => self.charge_store_get(args),
            "chargeThresholdStore.ready" => Ok(json!(self.state().charge.ready)),
            "chargeThresholdStore.set" => self.charge_store_set(args),
            "chargeThresholdStore.reload" => {
                self.state().charge.reload();
                Ok(Value::Null)
            }
            "chargeThresholdStore.dump" => Ok(json!(self.state().charge.dump())),
            _ => return None,
        })
    }

    fn call_plugged_store(
        &mut self,
        member: &str,
        args: &[Value],
    ) -> Option<Result<Value, AppletError>> {
        Some(match member {
            "pluggedSinceStore.path" => Ok(json!(self.state().plugged.path.to_string_lossy())),
            "pluggedSinceStore.get" => self.plugged_store_get(args),
            "pluggedSinceStore.ready" => Ok(json!(self.state().plugged.ready)),
            "pluggedSinceStore.set" => self.plugged_store_set(args),
            "pluggedSinceStore.reload" => {
                self.state().plugged.reload();
                Ok(Value::Null)
            }
            "pluggedSinceStore.dump" => Ok(json!(self.state().plugged.dump())),
            _ => return None,
        })
    }

    fn charge_store_get(&mut self, args: &[Value]) -> Result<Value, AppletError> {
        let key = arg_str(args, 0)?;
        if key != CHARGE_THRESHOLD_KEY {
            return Ok(Value::Null);
        }
        Ok(self
            .state()
            .charge
            .value
            .map(number_value)
            .unwrap_or(Value::Null))
    }

    fn charge_store_set(&mut self, args: &[Value]) -> Result<Value, AppletError> {
        let key = arg_str(args, 0)?;
        let Some(value) = args.get(1) else {
            return Err(bad_arg("set expects a value"));
        };
        if key != CHARGE_THRESHOLD_KEY || !valid_percentage(value) {
            return Ok(json!(false));
        }
        let number = value.as_f64().unwrap_or(0.0);
        self.state().charge.set(number);
        Ok(json!(true))
    }

    fn plugged_store_get(&mut self, args: &[Value]) -> Result<Value, AppletError> {
        let key = arg_str(args, 0)?;
        if key != PLUGGED_SINCE_KEY {
            return Ok(Value::Null);
        }
        Ok(self
            .state()
            .plugged
            .value
            .map(number_value)
            .unwrap_or(Value::Null))
    }

    fn plugged_store_set(&mut self, args: &[Value]) -> Result<Value, AppletError> {
        let key = arg_str(args, 0)?;
        let Some(value) = args.get(1) else {
            return Err(bad_arg("set expects a value"));
        };
        if key != PLUGGED_SINCE_KEY || !valid_stamp(value) {
            return Ok(json!(false));
        }
        let number = value.as_f64().unwrap_or(0.0);
        self.state().plugged.set(number);
        Ok(json!(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_ipc::applets::AppletErrorKind;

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
    fn ac_online_reads_mains_adapter_and_detects_discharging_on_ac() {
        assert!(ac_connected_while_discharging(Some(true), "Discharging"));
        assert!(!ac_connected_while_discharging(Some(true), "Charging"));
        assert!(!ac_connected_while_discharging(Some(true), "Full"));
        assert!(!ac_connected_while_discharging(Some(false), "Discharging"));
        assert!(!ac_connected_while_discharging(None, "Discharging"));

        let dir = temp_machine_dir("ac-online");
        let ac = dir.join("AC0");
        let battery = dir.join("BAT0");
        fs::create_dir_all(&ac).unwrap();
        fs::create_dir_all(&battery).unwrap();
        fs::write(ac.join("type"), "Mains\n").unwrap();
        fs::write(ac.join("online"), "1\n").unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        fs::write(battery.join("online"), "0\n").unwrap();
        assert_eq!(read_ac_online_in(&dir), Some(true));
        fs::write(ac.join("online"), "0\n").unwrap();
        assert_eq!(read_ac_online_in(&dir), Some(false));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read_ac_online_in(&dir), None);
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
    fn temp_machine_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-battery-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn external_machine_store_write_emits_settled_change_event() {
        use std::time::{Duration, Instant};
        let dir = temp_machine_dir("watch");
        let path = dir.join("charge-cap");
        fs::write(&path, machine_document(CHARGE_THRESHOLD_KEY, 60.0)).unwrap();
        let mut domain = BatteryDomain::with_machine_dir(dir.clone());
        assert_eq!(
            domain
                .call("chargeThresholdStore.get", &[json!("chargeThreshold")])
                .unwrap(),
            json!(60)
        );
        let watch_path = path.clone();
        domain.state().charge.watch = Some(
            crate::domains::events::spawn_test_file_watch(
                watch_path,
                "chargeThresholdStore.changed",
                Duration::from_millis(20),
                |p| machine_value_json(p, CHARGE_THRESHOLD_KEY, valid_percentage),
            )
            .expect("fake file watch spawns"),
        );
        std::thread::sleep(Duration::from_millis(60));
        fs::write(&path, machine_document(CHARGE_THRESHOLD_KEY, 75.0)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while events.is_empty() && Instant::now() < deadline {
            events.extend(domain.take_events());
            if events.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(events.len(), 1, "settled write event missing");
        assert_eq!(events[0].member, "chargeThresholdStore.changed");
        assert_eq!(
            events[0].value,
            json!({"key": "chargeThreshold", "value": 75})
        );
        assert_eq!(
            domain
                .call("chargeThresholdStore.get", &[json!("chargeThreshold")])
                .unwrap(),
            json!(75)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn own_write_guard_ignores_partial_event_until_verified() {
        let dir = temp_machine_dir("guard");
        let mut domain = BatteryDomain::with_machine_dir(dir.clone());
        domain.state().charge.watch = Some(
            crate::domains::events::spawn_test_filtered_watch(
                "sleep 0.03; printf 'partial\\n'",
                "chargeThresholdStore.changed",
                |_| Some(Value::Null),
            )
            .expect("fake file watch spawns"),
        );
        assert_eq!(
            domain
                .call(
                    "chargeThresholdStore.set",
                    &[json!("chargeThreshold"), json!(60)]
                )
                .unwrap(),
            json!(true)
        );
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(
            domain.take_events().is_empty(),
            "partial own-write event should be ignored"
        );
        assert_eq!(
            domain
                .call("chargeThresholdStore.get", &[json!("chargeThreshold")])
                .unwrap(),
            json!(60)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn machine_store_pending_verify_keeps_polling() {
        let dir = temp_machine_dir("needs-poll");
        let mut domain = BatteryDomain::with_machine_dir(dir.clone());
        assert!(!domain.needs_poll());
        domain
            .call(
                "chargeThresholdStore.set",
                &[json!("chargeThreshold"), json!(60)],
            )
            .unwrap();
        assert!(domain.needs_poll());
        let _ = domain.take_events();
        assert!(domain.needs_poll());
        domain.call("chargeThresholdStore.reload", &[]).unwrap();
        assert!(!domain.needs_poll());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn machine_store_ready_reload_and_dump_follow_the_file() {
        let dir = temp_machine_dir("reload");
        let path = dir.join("plugged-since");
        fs::write(&path, machine_document(PLUGGED_SINCE_KEY, 1_700_000_000.0)).unwrap();
        let mut domain = BatteryDomain::with_machine_dir(dir.clone());
        assert_eq!(
            domain.call("pluggedSinceStore.ready", &[]).unwrap(),
            json!(true)
        );
        assert_eq!(
            domain
                .call("pluggedSinceStore.get", &[json!("pluggedSince")])
                .unwrap(),
            json!(1_700_000_000)
        );
        fs::write(&path, machine_document(PLUGGED_SINCE_KEY, 1_700_000_100.0)).unwrap();
        assert_eq!(
            domain.call("pluggedSinceStore.reload", &[]).unwrap(),
            Value::Null
        );
        assert_eq!(
            domain
                .call("pluggedSinceStore.get", &[json!("pluggedSince")])
                .unwrap(),
            json!(1_700_000_100)
        );
        let dump = domain.call("pluggedSinceStore.dump", &[]).unwrap();
        assert!(dump.as_str().unwrap().contains("pluggedSince=1700000100"));
        fs::write(&path, "{broken").unwrap();
        domain.call("pluggedSinceStore.reload", &[]).unwrap();
        assert_eq!(
            domain
                .call("pluggedSinceStore.get", &[json!("pluggedSince")])
                .unwrap(),
            Value::Null
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
