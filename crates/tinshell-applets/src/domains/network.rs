//! Network throughput domain.
//!
//! Reads `/proc/net/dev` for the first non-loopback interface and computes
//! download and upload bit rates from counter deltas. Ring values scale against
//! the windowed maximum of the last `windowSeconds` samples, with `floor` as
//! the minimum ceiling.

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::{Domain, unknown};

pub const POLL_INTERVAL_MS: u64 = 1500;
pub const DEFAULT_FLOOR: f64 = 100_000.0;
pub const DEFAULT_WINDOW_SECONDS: f64 = 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetScale {
    pub floor: f64,
    pub window_seconds: f64,
}

impl Default for NetScale {
    fn default() -> Self {
        Self {
            floor: DEFAULT_FLOOR,
            window_seconds: DEFAULT_WINDOW_SECONDS,
        }
    }
}

impl NetScale {
    pub fn from_value(value: &Value) -> Result<Self, AppletError> {
        let Some(object) = value.as_object() else {
            return Err(AppletError {
                kind: AppletErrorKind::BadArg,
                message: "netState scale must be an object".to_string(),
            });
        };
        let floor = optional_number(object.get("floor"), DEFAULT_FLOOR)?;
        let window_seconds = optional_number(object.get("windowSeconds"), DEFAULT_WINDOW_SECONDS)?;
        Ok(Self {
            floor,
            window_seconds,
        })
    }

    pub fn window_size(self) -> usize {
        let size = (self.window_seconds / (POLL_INTERVAL_MS as f64 / 1000.0)).round();
        if !size.is_finite() || size < 1.0 {
            1
        } else {
            size as usize
        }
    }
}

fn optional_number(value: Option<&Value>, fallback: f64) -> Result<f64, AppletError> {
    match value {
        None => Ok(fallback),
        Some(Value::Number(number)) => number.as_f64().ok_or_else(|| AppletError {
            kind: AppletErrorKind::BadArg,
            message: "scale numbers must be finite".to_string(),
        }),
        Some(_) => Err(AppletError {
            kind: AppletErrorKind::BadArg,
            message: "scale numbers must be numeric".to_string(),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetState {
    pub down: f64,
    pub up: f64,
    pub down_ring: f64,
    pub up_ring: f64,
}

impl Default for NetState {
    fn default() -> Self {
        Self {
            down: 0.0,
            up: 0.0,
            down_ring: 0.0,
            up_ring: 0.0,
        }
    }
}

/// First non-loopback interface name with a numeric counter line.
pub fn find_iface(dev: &str) -> Option<String> {
    for line in dev.lines() {
        let trimmed = line.trim();
        let Some((name, rest)) = trimmed.split_once(':') else {
            continue;
        };
        if name.is_empty()
            || name == "lo"
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        {
            continue;
        }
        let rest = rest.trim_start();
        if rest
            .split_whitespace()
            .next()
            .is_some_and(|token| token.chars().all(|c| c.is_ascii_digit()))
        {
            return Some(name.to_string());
        }
    }
    None
}

/// Parse one `/proc/net/dev` line into `(rx_bytes, tx_bytes)`.
///
/// The first number after the colon is rx_bytes and the ninth is tx_bytes.
/// Lines with fewer than nine counters or a non-numeric counter are rejected.
pub fn parse_counters(line: &str) -> Option<(u64, u64)> {
    let trimmed = line.trim();
    let (name, rest) = trimmed.split_once(':')?;
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return None;
    }
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.len() < 9 {
        return None;
    }
    let mut numbers = fields.iter().take(9);
    let rx = numbers.next()?.parse::<u64>().ok()?;
    for _ in 0..7 {
        numbers.next()?.parse::<u64>().ok()?;
    }
    let tx = numbers.next()?.parse::<u64>().ok()?;
    Some((rx, tx))
}

/// Find one interface's counters in a `/proc/net/dev` document.
pub fn read_counters(dev: &str, name: &str) -> Option<(u64, u64)> {
    for line in dev.lines() {
        if line.trim().starts_with(&format!("{name}:")) {
            return parse_counters(line);
        }
    }
    None
}

/// Stateful counter accumulator for one network interface.
#[derive(Debug, Default)]
pub struct NetTracker {
    prev_rx: u64,
    prev_tx: u64,
    prev_time_us: f64,
    first_poll: bool,
    down_window: VecDeque<f64>,
    up_window: VecDeque<f64>,
}

impl NetTracker {
    pub fn new() -> Self {
        Self {
            first_poll: true,
            ..Self::default()
        }
    }

    /// Feed one counter reading at `now_us` microseconds.
    pub fn tick(&mut self, rx: u64, tx: u64, now_us: f64, scale: NetScale) -> NetState {
        let elapsed = (now_us - self.prev_time_us) / 1_000_000.0;
        if self.first_poll || elapsed <= 0.0 {
            self.reset(rx, tx, now_us);
            return NetState::default();
        }
        let rx_delta = rx.saturating_sub(self.prev_rx);
        let tx_delta = tx.saturating_sub(self.prev_tx);
        let down_bps = ((rx_delta as f64 * 8.0) / elapsed).round();
        let up_bps = ((tx_delta as f64 * 8.0) / elapsed).round();
        self.reset(rx, tx, now_us);

        self.down_window.push_back(down_bps);
        self.up_window.push_back(up_bps);
        let max_len = scale.window_size().max(1);
        while self.down_window.len() > max_len {
            self.down_window.pop_front();
        }
        while self.up_window.len() > max_len {
            self.up_window.pop_front();
        }
        let ceiling_down = window_max(&self.down_window).max(scale.floor);
        let ceiling_up = window_max(&self.up_window).max(scale.floor);
        let down_ring = ((down_bps / ceiling_down) * 100.0).round().min(100.0);
        let up_ring = ((up_bps / ceiling_up) * 100.0).round().min(100.0);
        NetState {
            down: down_bps,
            up: up_bps,
            down_ring,
            up_ring,
        }
    }

    fn reset(&mut self, rx: u64, tx: u64, now_us: f64) {
        self.prev_rx = rx;
        self.prev_tx = tx;
        self.prev_time_us = now_us;
        self.first_poll = false;
    }
}

fn window_max(window: &VecDeque<f64>) -> f64 {
    window.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// Reads `/proc/net/dev` and supplies the current time in microseconds.
pub trait NetworkProvider: Send {
    fn read_dev(&mut self) -> Option<String>;
    fn now_us(&mut self) -> f64;
}

/// Default provider backed by `/proc/net/dev` and the system clock.
pub struct ProcNetworkProvider;

impl NetworkProvider for ProcNetworkProvider {
    fn read_dev(&mut self) -> Option<String> {
        std::fs::read_to_string("/proc/net/dev").ok()
    }

    fn now_us(&mut self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros() as f64)
            .unwrap_or(0.0)
    }
}

struct NetworkState {
    provider: Box<dyn NetworkProvider>,
    iface: Option<String>,
    tracker: NetTracker,
    last: NetState,
}

impl NetworkState {
    fn poll(&mut self, scale: NetScale) {
        let Some(dev) = self.provider.read_dev() else {
            return;
        };
        if self.iface.is_none() {
            self.iface = find_iface(&dev);
        }
        let Some(name) = self.iface.clone() else {
            return;
        };
        let Some((rx, tx)) = read_counters(&dev, &name) else {
            return;
        };
        let now = self.provider.now_us();
        self.last = self.tracker.tick(rx, tx, now, scale);
    }
}

#[derive(Default)]
pub struct NetworkDomain {
    inner: Option<NetworkState>,
}

#[allow(non_upper_case_globals)]
pub const NetworkDomain: NetworkDomain = NetworkDomain { inner: None };

impl NetworkDomain {
    pub fn with_provider(provider: Box<dyn NetworkProvider>) -> Self {
        Self {
            inner: Some(NetworkState {
                provider,
                iface: None,
                tracker: NetTracker::new(),
                last: NetState::default(),
            }),
        }
    }

    fn state(&mut self) -> &mut NetworkState {
        self.inner.get_or_insert_with(|| NetworkState {
            provider: Box::new(ProcNetworkProvider),
            iface: None,
            tracker: NetTracker::new(),
            last: NetState::default(),
        })
    }
}

impl Domain for NetworkDomain {
    fn name(&self) -> &'static str {
        "network"
    }

    fn members(&self) -> &'static [&'static str] {
        &["netState"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "netState" => {
                let scale = match args.first() {
                    Some(value) if !value.is_null() => NetScale::from_value(value)?,
                    _ => NetScale::default(),
                };
                let state = self.state();
                state.poll(scale);
                serde_json::to_value(state.last).map_err(|error| AppletError {
                    kind: AppletErrorKind::CallFailed,
                    message: error.to_string(),
                })
            }
            other => unknown("network", other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct FakeProvider {
        shared: std::sync::Arc<std::sync::Mutex<(String, f64)>>,
    }

    impl NetworkProvider for FakeProvider {
        fn read_dev(&mut self) -> Option<String> {
            Some(self.shared.lock().unwrap().0.clone())
        }

        fn now_us(&mut self) -> f64 {
            self.shared.lock().unwrap().1
        }
    }

    const DEV: &str = "Inter-|   Receive\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n  wlan0: 1000 2 0 0 0 0 0 0 2000 3 0 0 0 0 0 0\n";

    #[test]
    fn iface_and_counter_parsing_follow_proc_layout() {
        assert_eq!(find_iface(DEV).as_deref(), Some("wlan0"));
        assert_eq!(
            parse_counters("  wlan0: 1000 2 0 0 0 0 0 0 2000 3 0 0"),
            Some((1000, 2000))
        );
        assert_eq!(parse_counters("eth0: 1 2 3"), None);
        assert_eq!(parse_counters("eth0: a 1 1 1 1 1 1 1 2"), None);
        assert_eq!(read_counters(DEV, "wlan0"), Some((1000, 2000)));
        assert_eq!(read_counters(DEV, "eth0"), None);
        assert_eq!(find_iface("  lo: 1 2 3 4 5 6 7 8 9 0"), None);
    }

    #[test]
    fn first_poll_seeds_counters_and_returns_zero() {
        let mut tracker = NetTracker::new();
        let scale = NetScale::default();
        assert_eq!(
            tracker.tick(1000, 2000, 1_000_000.0, scale),
            NetState::default()
        );
        let state = tracker.tick(2000, 3000, 3_000_000.0, scale);
        // 1000 bytes over 2 s = 4000 bits/s; floor 100000 keeps ring at 4.
        assert_eq!(state.down, 4000.0);
        assert_eq!(state.up, 4000.0);
        assert_eq!(state.down_ring, 4.0);
        assert_eq!(state.up_ring, 4.0);
    }

    #[test]
    fn ring_scales_against_windowed_max_and_clamps_at_100() {
        let mut tracker = NetTracker::new();
        let scale = NetScale {
            floor: 1000.0,
            window_seconds: 3.0,
        };
        tracker.tick(0, 0, 0.0, scale);
        let peak = tracker.tick(1_250_000, 0, 1_000_000.0, scale);
        assert_eq!(peak.down, 10_000_000.0);
        assert_eq!(peak.down_ring, 100.0);
        let smaller = tracker.tick(1_375_000, 0, 2_000_000.0, scale);
        assert_eq!(smaller.down, 1_000_000.0);
        assert_eq!(smaller.down_ring, 10.0);
        // Window size for 3 s at 1.5 s polls is 2: the next sample ages the
        // peak out and the smaller reading becomes the ceiling.
        let after = tracker.tick(1_500_000, 0, 3_000_000.0, scale);
        assert_eq!(after.down, 1_000_000.0);
        assert_eq!(after.down_ring, 100.0);
    }

    #[test]
    fn counter_reset_reads_as_zero_delta() {
        let mut tracker = NetTracker::new();
        let scale = NetScale::default();
        tracker.tick(5000, 5000, 1.0, scale);
        let state = tracker.tick(100, 100, 2_000_001.0, scale);
        assert_eq!(state.down, 0.0);
        assert_eq!(state.up, 0.0);
    }

    #[test]
    fn scale_parsing_rejects_non_object_and_non_numeric() {
        assert_eq!(
            NetScale::from_value(&json!({})).unwrap(),
            NetScale::default()
        );
        assert_eq!(
            NetScale::from_value(&json!({"floor": 5, "windowSeconds": 12})).unwrap(),
            NetScale {
                floor: 5.0,
                window_seconds: 12.0
            }
        );
        assert_eq!(
            NetScale::from_value(&json!("bad")).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            NetScale::from_value(&json!({"floor": "x"}))
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
    }

    #[test]
    fn domain_polls_injected_provider_and_serializes_camel_case() {
        let shared = std::sync::Arc::new(std::sync::Mutex::new((DEV.to_string(), 0.0)));
        let mut domain = NetworkDomain::with_provider(Box::new(FakeProvider {
            shared: std::sync::Arc::clone(&shared),
        }));
        let scale = json!({"floor": 1000, "windowSeconds": 1.5});
        let first = domain
            .call("netState", std::slice::from_ref(&scale))
            .unwrap();
        assert_eq!(
            first,
            json!({"down": 0.0, "up": 0.0, "downRing": 0.0, "upRing": 0.0})
        );
        {
            let mut state = shared.lock().unwrap();
            state.0 = DEV.replace("1000 2", "2000 2").replace("2000 3", "4000 3");
            state.1 = 1_000_000.0;
        }
        let second = domain.call("netState", &[scale]).unwrap();
        assert_eq!(
            second,
            json!({"down": 8000.0, "up": 16000.0, "downRing": 100.0, "upRing": 100.0})
        );
        let unknown = domain.call("nope", &[]).unwrap_err();
        assert_eq!(unknown.kind, AppletErrorKind::UnknownPath);
    }
}
