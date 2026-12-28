//! Bluetooth controller throughput sampling.

use std::collections::VecDeque;
use std::os::fd::RawFd;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::network::{DEFAULT_FLOOR, DEFAULT_WINDOW_SECONDS, NetScale, POLL_INTERVAL_MS};

pub const RATE_POLL_INTERVAL_MS: u64 = POLL_INTERVAL_MS;
pub const RATE_DEFAULT_FLOOR: f64 = DEFAULT_FLOOR;
pub const RATE_DEFAULT_WINDOW_SECONDS: f64 = DEFAULT_WINDOW_SECONDS;

/// Controller receive/transmit bit rates and their scaled ring values.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothRateState {
    pub down: f64,
    pub up: f64,
    pub down_ring: f64,
    pub up_ring: f64,
}

impl Default for BluetoothRateState {
    fn default() -> Self {
        Self {
            down: 0.0,
            up: 0.0,
            down_ring: 0.0,
            up_ring: 0.0,
        }
    }
}

/// Reads cumulative controller counters and supplies the current time.
pub trait BluetoothRateProvider: Send {
    fn read_counters(&mut self) -> Option<(u32, u32)>;
    fn now_us(&mut self) -> f64;
}

const AF_BLUETOOTH: libc::c_int = 31;
const BTPROTO_HCI: libc::c_int = 1;
const HCIGETDEVINFO: libc::c_ulong = 0x8004_48d3;
const HCI_MAX_SCAN_ID: u16 = 15;

#[repr(C)]
pub(super) struct HciDevStats {
    pub(super) err_rx: u32,
    pub(super) err_tx: u32,
    pub(super) cmd_tx: u32,
    pub(super) evt_rx: u32,
    pub(super) acl_tx: u32,
    pub(super) acl_rx: u32,
    pub(super) sco_tx: u32,
    pub(super) sco_rx: u32,
    pub(super) byte_rx: u32,
    pub(super) byte_tx: u32,
}

#[repr(C)]
pub(super) struct HciDevInfo {
    pub(super) dev_id: u16,
    pub(super) name: [libc::c_char; 8],
    pub(super) bdaddr: [u8; 6],
    pub(super) flags: u32,
    pub(super) dev_type: u8,
    pub(super) features: [u8; 8],
    pub(super) pkt_type: u32,
    pub(super) link_policy: u32,
    pub(super) link_mode: u32,
    pub(super) acl_mtu: u16,
    pub(super) acl_pkts: u16,
    pub(super) sco_mtu: u16,
    pub(super) sco_pkts: u16,
    pub(super) stat: HciDevStats,
}

/// HCI controller counter provider backed by `HCIGETDEVINFO`.
pub struct HciRateProvider {
    fd: Option<RawFd>,
    dev_id: Option<u16>,
}

impl HciRateProvider {
    pub fn new() -> Self {
        Self {
            fd: None,
            dev_id: None,
        }
    }

    #[allow(unsafe_code)]
    fn ensure_fd(&mut self) -> Option<RawFd> {
        if self.fd.is_none() {
            // SAFETY: socket with static address family and protocol opens a
            // Bluetooth control fd; a negative result is checked before use.
            let fd = unsafe {
                libc::socket(
                    AF_BLUETOOTH,
                    libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                    BTPROTO_HCI,
                )
            };
            if fd < 0 {
                return None;
            }
            self.fd = Some(fd);
        }
        self.fd
    }

    #[allow(unsafe_code)]
    fn query(fd: RawFd, dev_id: u16) -> Option<(u32, u32)> {
        // SAFETY: HciDevInfo is a plain C struct of integers, so all-zero it
        // is a valid initial value.
        let mut info: HciDevInfo = unsafe { std::mem::zeroed() };
        info.dev_id = dev_id;
        // SAFETY: fd is a live HCI socket and info is a writable HciDevInfo
        // whose size matches the kernel's HCIGETDEVINFO copy-out struct.
        let result = unsafe { libc::ioctl(fd, HCIGETDEVINFO, &mut info as *mut HciDevInfo) };
        if result == 0 {
            Some((info.stat.byte_rx, info.stat.byte_tx))
        } else {
            None
        }
    }
}

impl Default for HciRateProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HciRateProvider {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(fd) = self.fd.take() {
            // SAFETY: fd was returned by socket and taken once, so closing it
            // here neither double-closes nor touches a borrowed descriptor.
            unsafe {
                libc::close(fd);
            }
        }
    }
}

impl BluetoothRateProvider for HciRateProvider {
    fn read_counters(&mut self) -> Option<(u32, u32)> {
        let fd = self.ensure_fd()?;
        if let Some(id) = self.dev_id
            && let Some(counters) = Self::query(fd, id)
        {
            return Some(counters);
        }
        self.dev_id = None;
        for id in 0..=HCI_MAX_SCAN_ID {
            if let Some(counters) = Self::query(fd, id) {
                self.dev_id = Some(id);
                return Some(counters);
            }
        }
        None
    }

    fn now_us(&mut self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros() as f64)
            .unwrap_or(0.0)
    }
}

enum CounterDelta {
    Delta(u64),
    Reset,
}

fn counter_delta(prev: u32, curr: u32) -> CounterDelta {
    if curr >= prev {
        return CounterDelta::Delta(u64::from(curr - prev));
    }
    // A drop in the upper half from near 2^32 is a wrap; a lower-half drop
    // is a controller reset and only re-seeds the baseline.
    if prev >= 1 << 31 && curr < 1 << 31 {
        CounterDelta::Delta((1u64 << 32) - u64::from(prev) + u64::from(curr))
    } else {
        CounterDelta::Reset
    }
}

/// Stateful 32-bit counter accumulator for one Bluetooth controller.
#[derive(Debug)]
pub struct BluetoothRateTracker {
    prev_rx: u32,
    prev_tx: u32,
    prev_time_us: f64,
    first_poll: bool,
    down_window: VecDeque<f64>,
    up_window: VecDeque<f64>,
}

impl Default for BluetoothRateTracker {
    fn default() -> Self {
        Self {
            prev_rx: 0,
            prev_tx: 0,
            prev_time_us: 0.0,
            first_poll: true,
            down_window: VecDeque::new(),
            up_window: VecDeque::new(),
        }
    }
}

impl BluetoothRateTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invalidate(&mut self) {
        *self = Self::default();
    }

    pub fn tick(&mut self, rx: u32, tx: u32, now_us: f64, scale: NetScale) -> BluetoothRateState {
        let elapsed = (now_us - self.prev_time_us) / 1_000_000.0;
        if self.first_poll || !elapsed.is_finite() || elapsed <= 0.0 {
            self.seed(rx, tx, now_us);
            return BluetoothRateState::default();
        }
        let rx_delta = counter_delta(self.prev_rx, rx);
        let tx_delta = counter_delta(self.prev_tx, tx);
        let (CounterDelta::Delta(rx_bytes), CounterDelta::Delta(tx_bytes)) = (rx_delta, tx_delta)
        else {
            self.seed(rx, tx, now_us);
            return self.record(0.0, 0.0, scale);
        };
        let down_bps = ((rx_bytes as f64 * 8.0) / elapsed).round();
        let up_bps = ((tx_bytes as f64 * 8.0) / elapsed).round();
        self.seed(rx, tx, now_us);
        self.record(down_bps, up_bps, scale)
    }

    fn seed(&mut self, rx: u32, tx: u32, now_us: f64) {
        self.prev_rx = rx;
        self.prev_tx = tx;
        self.prev_time_us = now_us;
        self.first_poll = false;
    }

    fn record(&mut self, down_bps: f64, up_bps: f64, scale: NetScale) -> BluetoothRateState {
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
        let down_ring = if ceiling_down > 0.0 {
            ((down_bps / ceiling_down) * 100.0)
                .round()
                .clamp(0.0, 100.0)
        } else {
            0.0
        };
        let up_ring = if ceiling_up > 0.0 {
            ((up_bps / ceiling_up) * 100.0).round().clamp(0.0, 100.0)
        } else {
            0.0
        };
        BluetoothRateState {
            down: down_bps,
            up: up_bps,
            down_ring,
            up_ring,
        }
    }
}

fn window_max(window: &VecDeque<f64>) -> f64 {
    window.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

pub(super) struct BluetoothRateSampler {
    provider: Box<dyn BluetoothRateProvider>,
    tracker: BluetoothRateTracker,
    last: BluetoothRateState,
}

impl BluetoothRateSampler {
    pub(super) fn new(provider: Box<dyn BluetoothRateProvider>) -> Self {
        Self {
            provider,
            tracker: BluetoothRateTracker::new(),
            last: BluetoothRateState::default(),
        }
    }

    pub(super) fn poll(&mut self, scale: NetScale) -> BluetoothRateState {
        let Some((rx, tx)) = self.provider.read_counters() else {
            self.tracker.invalidate();
            self.last = BluetoothRateState::default();
            return self.last;
        };
        let now = self.provider.now_us();
        self.last = self.tracker.tick(rx, tx, now, scale);
        self.last
    }
}
