//! Tablet-mode watchdog domain.
//!
//! The latch reads the SW_TABLET_MODE switch and the screen accelerometer.
//! Entering tablet mode needs the fold signature (switch flipped and screen
//! tilted off-vertical); leaving needs the unfold signature (switch cleared and
//! screen landscape-upright). When the accelerometer is untrusted the watchdog
//! falls back to the raw switch so exit is always possible.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::{Domain, DomainEvent, unknown};

pub const DEFAULT_SWITCH_DEVICE: &str = "/dev/input/event15";
pub const DEFAULT_ACCEL_DEVICE: &str = "iio:device2";
pub const TABLET_DEBOUNCE: Duration = Duration::from_millis(500);
pub const HELPER_POLL_MS: u64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabletOverride {
    On,
    Off,
    Auto,
}

impl TabletOverride {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabletFallback {
    SwitchOnly,
    NeverEnter,
}

/// Parsed helper reading: switch, accel trust, fold tilt, landscape upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperReading {
    pub sw: bool,
    pub trusted: bool,
    pub tilted: bool,
    pub landscape_upright: bool,
}

/// Parse one `SW:x TRUST:x TILT:x LU:x` line. Malformed lines return `None`.
pub fn parse_helper_line(line: &str) -> Option<HelperReading> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("SW:")?;
    let mut parts = rest.split(' ');
    let sw = parse_bit(parts.next()?)?;
    let trust = parts.next()?.strip_prefix("TRUST:")?;
    let trusted = parse_bit(trust)?;
    let tilt = parts.next()?.strip_prefix("TILT:")?;
    let tilted = parse_bit(tilt)?;
    let lu = parts.next()?.strip_prefix("LU:")?;
    let landscape_upright = parse_bit(lu)?;
    if parts.next().is_some() {
        return None;
    }
    Some(HelperReading {
        sw,
        trusted,
        tilted,
        landscape_upright,
    })
}

fn parse_bit(raw: &str) -> Option<bool> {
    match raw {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchdogState {
    pub override_mode: TabletOverride,
    pub switch: bool,
    pub trusted: bool,
    pub tilted: bool,
    pub landscape_upright: bool,
    pub tablet: bool,
}

impl Default for WatchdogState {
    fn default() -> Self {
        Self {
            override_mode: TabletOverride::Auto,
            switch: false,
            trusted: false,
            tilted: false,
            landscape_upright: false,
            tablet: false,
        }
    }
}

/// Tablet latch with the 500 ms enter debounce and immediate exit.
#[derive(Debug)]
pub struct TabletWatchdog {
    fallback: TabletFallback,
    state: WatchdogState,
    pending_enter_since: Option<Instant>,
    last_notified: Option<bool>,
    pending_edges: Vec<bool>,
}

impl TabletWatchdog {
    pub fn new(fallback: TabletFallback) -> Self {
        Self {
            fallback,
            state: WatchdogState::default(),
            pending_enter_since: None,
            last_notified: None,
            pending_edges: Vec::new(),
        }
    }

    pub fn state(&self) -> &WatchdogState {
        &self.state
    }

    pub fn effective_tablet(&self) -> bool {
        match self.state.override_mode {
            TabletOverride::On => true,
            TabletOverride::Off => false,
            TabletOverride::Auto => self.state.tablet,
        }
    }

    pub fn set_override(&mut self, mode: TabletOverride) {
        self.state.override_mode = mode;
    }

    /// Feed one helper reading. Updates the latch and debounce. Returns the new
    /// effective state when it changed and is ready to notify.
    pub fn apply_reading(&mut self, reading: HelperReading, now: Instant) -> Option<bool> {
        self.state.switch = reading.sw;
        self.state.trusted = reading.trusted;
        self.state.tilted = reading.tilted;
        self.state.landscape_upright = reading.landscape_upright;
        self.latch();
        self.commit(now)
    }

    pub fn set_override_at(&mut self, mode: TabletOverride, now: Instant) -> Option<bool> {
        self.state.override_mode = mode;
        if mode != TabletOverride::Auto {
            self.pending_enter_since = None;
            let current = self.effective_tablet();
            if self.last_notified == Some(current) {
                return None;
            }
            self.last_notified = Some(current);
            self.pending_edges.push(current);
            return Some(current);
        }
        self.commit(now)
    }

    /// Commit a pending enter once the debounce deadline has passed.
    pub fn tick(&mut self, now: Instant) -> Option<bool> {
        self.commit(now)
    }

    /// Instant when a pending enter debounce becomes committable.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.pending_enter_since
            .filter(|_| self.effective_tablet() && self.last_notified != Some(true))
            .map(|since| since + TABLET_DEBOUNCE)
    }

    /// Take committed notification edges since the last drain.
    pub fn take_edges(&mut self) -> Vec<bool> {
        std::mem::take(&mut self.pending_edges)
    }

    fn latch(&mut self) {
        if self.state.override_mode != TabletOverride::Auto {
            return;
        }
        if self.state.trusted {
            if !self.state.tablet && self.state.switch && self.state.tilted {
                self.state.tablet = true;
            } else if self.state.tablet && !self.state.switch && self.state.landscape_upright {
                self.state.tablet = false;
            }
        } else if self.fallback == TabletFallback::SwitchOnly {
            self.state.tablet = self.state.switch;
        }
    }

    fn commit(&mut self, now: Instant) -> Option<bool> {
        let current = self.effective_tablet();
        if self.last_notified == Some(current) {
            if self.pending_enter_since.is_some() && !current {
                self.pending_enter_since = None;
            }
            return None;
        }
        if current {
            let since = *self.pending_enter_since.get_or_insert(now);
            if now.duration_since(since) < TABLET_DEBOUNCE {
                return None;
            }
            self.pending_enter_since = None;
            self.last_notified = Some(true);
            self.pending_edges.push(true);
            return Some(true);
        }
        self.pending_enter_since = None;
        self.last_notified = Some(false);
        self.pending_edges.push(false);
        Some(false)
    }

    pub fn info_string(&self) -> String {
        let s = &self.state;
        format!(
            "override={} switch={} trusted={} tilted={} tablet={}",
            s.override_mode.as_str(),
            s.switch,
            s.trusted,
            s.tilted,
            if self.effective_tablet() { "yes" } else { "no" }
        )
    }
}

/// The SW_TABLET_MODE switch device from `/proc/bus/input/devices`.
pub fn probe_switch_device(contents: &str) -> String {
    for block in contents.split("\n\n") {
        if block.contains("Name=\"Asus WMI hotkeys\"")
            && let Some(handlers) = block
                .lines()
                .find_map(|line| line.split_once("Handlers=").map(|(_, rest)| rest))
        {
            for token in handlers.split_whitespace() {
                if token.starts_with("event")
                    && token[5..].chars().all(|c| c.is_ascii_digit())
                    && token.len() > 5
                {
                    return format!("/dev/input/{token}");
                }
            }
        }
    }
    DEFAULT_SWITCH_DEVICE.to_string()
}

/// Pick the accelerometer directory under `/sys/bus/iio/devices`.
pub fn find_accel_device(dir: &Path) -> String {
    let Ok(entries) = fs::read_dir(dir) else {
        return DEFAULT_ACCEL_DEVICE.to_string();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    for name in &names {
        if fs::read_to_string(dir.join(name).join("name"))
            .map(|text| text.trim() == "accel_3d")
            .unwrap_or(false)
        {
            return name.clone();
        }
    }
    for name in &names {
        if dir.join(name).join("in_accel_x_raw").exists() {
            return name.clone();
        }
    }
    DEFAULT_ACCEL_DEVICE.to_string()
}

fn read_switch_device() -> String {
    fs::read_to_string("/proc/bus/input/devices")
        .map(|text| probe_switch_device(&text))
        .unwrap_or_else(|_| DEFAULT_SWITCH_DEVICE.to_string())
}

fn read_accel_device() -> String {
    find_accel_device(Path::new("/sys/bus/iio/devices"))
}

const HELPER_PY: &str = r#"import fcntl, os, struct, sys, math, time
fd = None
sw = 0
try:
    fd = os.open(sys.argv[1], os.O_RDONLY)
    buf = fcntl.ioctl(fd, 0x8010451b, b"\0"*16)
    sw = 1 if struct.unpack("I", buf[:4])[0] & 0x2 else 0
except OSError:
    pass
def rd(a):
    try:
        return int(open("/sys/bus/iio/devices/%s/in_accel_%s_raw" % (sys.argv[3], a)).read())
    except (OSError, ValueError):
        return 0
def read_sw():
    global sw
    if fd is None:
        return
    try:
        b = fcntl.ioctl(fd, 0x8010451b, b"\0"*16)
        sw = 1 if struct.unpack("I", b[:4])[0] & 0x2 else 0
    except OSError:
        pass
def state():
    x, y, z = rd("x"), rd("y"), rd("z")
    mag = math.sqrt(x*x + y*y + z*z)
    trust = 1 if 40 < mag < 260 else 0
    tilted = 1 if (trust and abs(z)/mag > 0.5) else 0
    lu = 1 if (trust and abs(y)/mag > 0.7 and abs(z)/mag < 0.5) else 0
    return "SW:%d TRUST:%d TILT:%d LU:%d" % (sw, trust, tilted, lu)
def emit():
    try:
        print(state(), flush=True)
    except (BrokenPipeError, OSError):
        raise SystemExit
if len(sys.argv) > 2 and sys.argv[2].startswith("poll"):
    interval = 0.5
    if ":" in sys.argv[2]:
        try:
            interval = float(sys.argv[2].split(":", 1)[1])
        except ValueError:
            pass
    if fd is None:
        raise SystemExit
    interval = max(interval, 0.05)
    last = None
    while True:
        read_sw()
        s = state()
        if s != last:
            last = s
            emit()
        time.sleep(interval)
emit()
while fd is not None:
    data = os.read(fd, 24)
    if len(data) < 24:
        break
    etype, ecode, evalue = struct.unpack_from("HHi", data, 16)
    if etype == 0x03 and ecode == 0x05:
        sw = evalue
        emit()
"#;

/// Live sensor helpers stay off in unit tests and isolated development runs.
fn helper_spawning_enabled() -> bool {
    !cfg!(test) && std::env::var("TINSHELL_DEV").ok().as_deref() != Some("1")
}

/// Subscription to the process-wide tablet helper. Dropping the last
/// subscription stops the helper child.
pub struct TabletSubscription {
    id: u64,
}

struct HubState {
    next: u64,
    subscribers: BTreeMap<u64, mpsc::Sender<HelperReading>>,
    stop: Option<Arc<AtomicBool>>,
    child: Option<Arc<Mutex<Option<Child>>>>,
    join: Option<JoinHandle<()>>,
}

fn hub() -> &'static Mutex<HubState> {
    static HUB: OnceLock<Mutex<HubState>> = OnceLock::new();
    HUB.get_or_init(|| {
        Mutex::new(HubState {
            next: 1,
            subscribers: BTreeMap::new(),
            stop: None,
            child: None,
            join: None,
        })
    })
}

impl HubState {
    fn start_helper(&mut self) {
        if self.stop.is_some() || !helper_spawning_enabled() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let thread_stop = Arc::clone(&stop);
        let thread_child = Arc::clone(&child_slot);
        let join = std::thread::Builder::new()
            .name("tinshell-tablet-helper".to_string())
            .spawn(move || {
                let event_device = find_event_device();
                let device = event_device.clone().unwrap_or_else(read_switch_device);
                let accel = read_accel_device();
                let poll = event_device.is_none();
                while !thread_stop.load(Ordering::SeqCst) {
                    let mut command = Command::new("python3");
                    command
                        .arg("-u")
                        .arg("-c")
                        .arg(HELPER_PY)
                        .arg(&device)
                        .arg(if poll {
                            format!("poll:{:.2}", HELPER_POLL_MS as f64 / 1000.0)
                        } else {
                            String::new()
                        })
                        .arg(&accel)
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null());
                    let Ok(mut child) = command.spawn() else {
                        std::thread::sleep(Duration::from_millis(250));
                        continue;
                    };
                    let stdout = child.stdout.take();
                    if let Ok(mut slot) = thread_child.lock() {
                        *slot = Some(child);
                    }
                    if let Some(stdout) = stdout {
                        use std::io::{BufRead, BufReader};
                        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                            if thread_stop.load(Ordering::SeqCst) {
                                break;
                            }
                            let Some(reading) = parse_helper_line(&line) else {
                                continue;
                            };
                            if let Ok(mut hub) = hub().lock() {
                                hub.subscribers
                                    .retain(|_, sender| sender.send(reading).is_ok());
                            }
                        }
                    }
                    if let Ok(mut slot) = thread_child.lock()
                        && let Some(mut child) = slot.take()
                    {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    for _ in 0..4 {
                        if thread_stop.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            })
            .ok();
        self.stop = Some(stop);
        self.child = Some(child_slot);
        self.join = join;
    }
}

/// Subscribe to shared sensor readings. One helper child serves every
/// subscriber in the process.
pub fn subscribe_tablet_helper(
    mut on_reading: impl FnMut(HelperReading) + Send + 'static,
) -> TabletSubscription {
    let (sender, receiver) = mpsc::channel::<HelperReading>();
    std::thread::Builder::new()
        .name("tinshell-tablet-dispatch".to_string())
        .spawn(move || {
            while let Ok(reading) = receiver.recv() {
                on_reading(reading);
            }
        })
        .ok();
    let mut hub = hub().lock().unwrap();
    let id = hub.next;
    hub.next += 1;
    hub.subscribers.insert(id, sender);
    hub.start_helper();
    TabletSubscription { id }
}

impl Drop for TabletSubscription {
    fn drop(&mut self) {
        let join = if let Ok(mut hub) = hub().lock() {
            hub.subscribers.remove(&self.id);
            if hub.subscribers.is_empty() {
                if let Some(stop) = hub.stop.take() {
                    stop.store(true, Ordering::SeqCst);
                }
                if let Some(child) = hub.child.take()
                    && let Ok(mut slot) = child.lock()
                    && let Some(child) = slot.as_mut()
                {
                    let _ = child.kill();
                }
                hub.join.take()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(join) = join {
            let _ = join.join();
        }
    }
}

struct DebounceTicker {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl DebounceTicker {
    fn spawn(watchdog: Arc<Mutex<TabletWatchdog>>, wake: Option<super::events::WakeFlag>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let join = std::thread::Builder::new()
            .name("tinshell-tablet-debounce".to_string())
            .spawn(move || {
                // Idle wake stays below TABLET_DEBOUNCE so a newly armed
                // debounce is still committed at its exact deadline.
                const IDLE_WAIT: Duration = Duration::from_millis(250);
                while !thread_stop.load(Ordering::SeqCst) {
                    let deadline = watchdog.lock().ok().and_then(|guard| guard.next_deadline());
                    let wait = match deadline {
                        Some(at) => at.saturating_duration_since(Instant::now()),
                        None => IDLE_WAIT,
                    };
                    std::thread::sleep(wait.max(Duration::from_millis(1)));
                    if let Ok(mut watchdog) = watchdog.lock()
                        && watchdog.tick(Instant::now()).is_some()
                        && let Some(flag) = &wake
                    {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
            })
            .ok();
        Self { stop, join }
    }
}

impl Drop for DebounceTicker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct TabletState {
    watchdog: Arc<Mutex<TabletWatchdog>>,
    started: bool,
    last_published: bool,
    helper: Option<TabletSubscription>,
    ticker: Option<DebounceTicker>,
}

impl Default for TabletState {
    fn default() -> Self {
        Self {
            watchdog: Arc::new(Mutex::new(TabletWatchdog::new(TabletFallback::SwitchOnly))),
            started: false,
            last_published: false,
            helper: None,
            ticker: None,
        }
    }
}

#[derive(Default)]
pub struct TabletDomain {
    inner: Option<TabletState>,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const TabletDomain: TabletDomain = TabletDomain {
    inner: None,
    wake: None,
};

impl TabletDomain {
    pub fn with_watchdog(watchdog: TabletWatchdog) -> Self {
        let initial = watchdog.effective_tablet();
        Self {
            inner: Some(TabletState {
                watchdog: Arc::new(Mutex::new(watchdog)),
                started: false,
                last_published: initial,
                helper: None,
                ticker: None,
            }),
            wake: None,
        }
    }

    fn state(&mut self) -> &mut TabletState {
        self.inner.get_or_insert_with(TabletState::default)
    }
}

impl Domain for TabletDomain {
    fn name(&self) -> &'static str {
        "tablet"
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake);
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "onTabletChange",
            "startTabletWatchdog",
            "setTabletOverride",
            "tabletInfo",
        ]
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        let state = self.state();
        let now = Instant::now();
        let edges = state
            .watchdog
            .lock()
            .map(|mut watchdog| {
                let _ = watchdog.tick(now);
                watchdog.take_edges()
            })
            .unwrap_or_default();
        let mut events = Vec::new();
        for current in edges {
            if current == state.last_published {
                continue;
            }
            state.last_published = current;
            events.push(DomainEvent::new(
                "onTabletChange",
                serde_json::json!({"event": [current]}),
            ));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "onTabletChange" => {
                let tablet = self
                    .state()
                    .watchdog
                    .lock()
                    .map(|w| w.effective_tablet())
                    .unwrap_or(false);
                Ok(serde_json::json!({"event": [tablet]}))
            }
            "startTabletWatchdog" => {
                let wake = self.wake.clone();
                let state = self.state();
                if !state.started {
                    state.started = true;
                    if helper_spawning_enabled() {
                        let shared = Arc::clone(&state.watchdog);
                        let helper_wake = wake.clone();
                        state.helper = Some(subscribe_tablet_helper(move |reading| {
                            let changed = if let Ok(mut watchdog) = shared.lock() {
                                watchdog.apply_reading(reading, Instant::now()).is_some()
                            } else {
                                false
                            };
                            if changed && let Some(flag) = &helper_wake {
                                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                            }
                        }));
                        state.ticker =
                            Some(DebounceTicker::spawn(Arc::clone(&state.watchdog), wake));
                    }
                }
                Ok(Value::Null)
            }
            "setTabletOverride" => {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "setTabletOverride expects on, off or auto".to_string(),
                    });
                };
                let Some(mode) = TabletOverride::parse(raw) else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: format!("invalid tablet override: {raw}"),
                    });
                };
                let changed = self
                    .state()
                    .watchdog
                    .lock()
                    .map_err(|_| AppletError {
                        kind: AppletErrorKind::CallFailed,
                        message: "tablet watchdog lock poisoned".to_string(),
                    })?
                    .set_override_at(mode, Instant::now())
                    .is_some();
                if changed {
                    super::events::notify_wake(&self.wake);
                }
                Ok(Value::Null)
            }
            "tabletInfo" => {
                let info = self
                    .state()
                    .watchdog
                    .lock()
                    .map(|w| w.info_string())
                    .unwrap_or_else(|_| "tablet watchdog unavailable".to_string());
                Ok(Value::String(info))
            }
            other => unknown("tablet", other),
        }
    }
}

fn find_event_device() -> Option<String> {
    const PROBE: &str = r#"import fcntl, os, re
text = open("/proc/bus/input/devices").read()
for block in text.split("\n\n"):
    h = "".join(l for l in block.split("\n") if l.startswith("H:"))
    m = re.search(r"event\d+", h)
    if not m:
        continue
    d = "/dev/input/" + m.group(0)
    try:
        fd = os.open(d, os.O_RDONLY)
    except OSError:
        continue
    try:
        types = fcntl.ioctl(fd, 0x80404520, b"\0"*64)
        if not (types[0] & 0x08):
            os.close(fd)
            continue
        sw = fcntl.ioctl(fd, 0x80404520 + 3, b"\0"*64)
        if sw[0] & 0x20:
            print(d)
            os.close(fd)
            break
    except OSError:
        pass
    os.close(fd)"#;
    let output = super::fs::run_bounded("python3", &["-c", PROBE], 2000).ok()?;
    if output.success {
        let text = output.stdout.trim();
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(sw: bool, trusted: bool, tilted: bool, lu: bool) -> HelperReading {
        HelperReading {
            sw,
            trusted,
            tilted,
            landscape_upright: lu,
        }
    }

    #[test]
    fn parse_helper_line_accepts_only_well_formed_lines() {
        assert_eq!(
            parse_helper_line(" SW:1 TRUST:1 TILT:0 LU:1 \n"),
            Some(reading(true, true, false, true))
        );
        assert_eq!(
            parse_helper_line("SW:0 TRUST:0 TILT:0 LU:0"),
            Some(reading(false, false, false, false))
        );
        assert_eq!(parse_helper_line("SW:2 TRUST:1 TILT:0 LU:0"), None);
        assert_eq!(parse_helper_line("SW:1 TRUST:1 TILT:0"), None);
        assert_eq!(parse_helper_line("SW:1 TRUST:1 TILT:0 LU:0 extra"), None);
        assert_eq!(parse_helper_line(""), None);
    }

    #[test]
    fn trusted_accel_latches_on_fold_and_exits_on_unfold() {
        let start = Instant::now();
        let mut wd = TabletWatchdog::new(TabletFallback::SwitchOnly);
        // The first reading notifies the unchanged false state.
        assert_eq!(
            wd.apply_reading(reading(true, true, false, false), start),
            Some(false)
        );
        // Fold signature enters after the debounce.
        let fold = reading(true, true, true, false);
        assert_eq!(wd.apply_reading(fold, start), None);
        assert_eq!(wd.tick(start + TABLET_DEBOUNCE), Some(true));
        // Holding at an arbitrary angle keeps the latch.
        assert_eq!(
            wd.apply_reading(
                reading(true, true, false, false),
                start + Duration::from_secs(1)
            ),
            None
        );
        assert!(wd.effective_tablet());
        // Clearing the switch without landscape upright keeps the latch.
        assert_eq!(
            wd.apply_reading(
                reading(false, true, false, false),
                start + Duration::from_secs(2)
            ),
            None
        );
        assert!(wd.effective_tablet());
        // Unfold exits immediately.
        assert_eq!(
            wd.apply_reading(
                reading(false, true, false, true),
                start + Duration::from_secs(2)
            ),
            Some(false)
        );
        assert!(!wd.effective_tablet());
    }

    #[test]
    fn untrusted_accel_falls_back_to_switch_only() {
        let start = Instant::now();
        let mut wd = TabletWatchdog::new(TabletFallback::SwitchOnly);
        assert_eq!(
            wd.apply_reading(reading(true, false, false, false), start),
            None
        );
        assert_eq!(wd.tick(start + TABLET_DEBOUNCE), Some(true));
        assert_eq!(
            wd.apply_reading(
                reading(false, false, false, false),
                start + Duration::from_secs(1)
            ),
            Some(false)
        );
    }

    #[test]
    fn override_wins_and_info_is_formatted() {
        let start = Instant::now();
        let mut wd = TabletWatchdog::new(TabletFallback::SwitchOnly);
        wd.set_override(TabletOverride::On);
        assert!(wd.effective_tablet());
        wd.set_override_at(TabletOverride::On, start);
        assert_eq!(
            wd.info_string(),
            "override=on switch=false trusted=false tilted=false tablet=yes"
        );
        wd.set_override(TabletOverride::Off);
        assert!(!wd.effective_tablet());
        assert_eq!(
            wd.info_string(),
            "override=off switch=false trusted=false tilted=false tablet=no"
        );
    }

    #[test]
    fn switch_device_probe_falls_back_to_event15() {
        let text = "I: Bus=0019\nN: Name=\"Asus WMI hotkeys\"\nH: Handlers=event7 rfkill\n\nI: Bus=0011\nN: Name=\"Other\"\nH: Handlers=event3\n";
        assert_eq!(probe_switch_device(text), "/dev/input/event7");
        assert_eq!(
            probe_switch_device("N: Name=\"Nothing\""),
            DEFAULT_SWITCH_DEVICE
        );
    }

    #[test]
    fn domain_members_validate_args_and_report_format() {
        let mut domain = TabletDomain::default();
        assert_eq!(
            domain
                .call("setTabletOverride", &[Value::String("bad".into())])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        domain
            .call("setTabletOverride", &[Value::String("on".into())])
            .unwrap();
        assert_eq!(
            domain.call("tabletInfo", &[]).unwrap(),
            Value::String("override=on switch=false trusted=false tilted=false tablet=yes".into())
        );
        assert_eq!(
            domain.call("onTabletChange", &[]).unwrap(),
            serde_json::json!({"event": [true]})
        );
        assert_eq!(
            domain.call("bogus", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }

    #[test]
    fn sensor_helper_stays_off_and_cleans_up_in_tests() {
        assert!(!helper_spawning_enabled());
        let mut domain = TabletDomain::default();
        domain.call("startTabletWatchdog", &[]).unwrap();
        let state = domain.inner.as_ref().unwrap();
        assert!(state.started);
        assert!(state.helper.is_none());
    }

    #[test]
    fn take_events_reports_effective_tablet_changes_once() {
        let mut domain = TabletDomain::default();
        let wake = Arc::new(AtomicBool::new(false));
        domain.attach_wake(Arc::clone(&wake));
        assert!(domain.take_events().is_empty());
        domain
            .call("setTabletOverride", &[Value::String("on".into())])
            .unwrap();
        assert!(wake.load(Ordering::SeqCst));
        wake.store(false, Ordering::SeqCst);
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "onTabletChange");
        assert_eq!(events[0].value, serde_json::json!({"event": [true]}));
        assert!(domain.take_events().is_empty());
        domain
            .call("setTabletOverride", &[Value::String("off".into())])
            .unwrap();
        let events = domain.take_events();
        assert_eq!(events[0].value, serde_json::json!({"event": [false]}));
    }
    #[test]
    fn debounce_tick_in_take_events_commits_trusted_fold_without_second_reading() {
        let mut domain =
            TabletDomain::with_watchdog(TabletWatchdog::new(TabletFallback::SwitchOnly));
        let past = Instant::now() - Duration::from_secs(1);
        domain
            .state()
            .watchdog
            .lock()
            .unwrap()
            .apply_reading(reading(true, true, true, false), past);
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "onTabletChange");
        assert_eq!(events[0].value, serde_json::json!({"event": [true]}));
        assert!(domain.take_events().is_empty());
        // Unfold exits immediately.
        domain
            .state()
            .watchdog
            .lock()
            .unwrap()
            .apply_reading(reading(false, true, false, true), Instant::now());
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].value, serde_json::json!({"event": [false]}));
    }

    #[test]
    fn fresh_fold_waits_for_the_debounce_deadline_before_emitting() {
        let mut domain =
            TabletDomain::with_watchdog(TabletWatchdog::new(TabletFallback::SwitchOnly));
        domain
            .state()
            .watchdog
            .lock()
            .unwrap()
            .apply_reading(reading(true, true, true, false), Instant::now());
        assert!(domain.take_events().is_empty());
        {
            let state = domain.state();
            let mut watchdog = state.watchdog.lock().unwrap();
            let deadline = watchdog.next_deadline().expect("debounce deadline");
            let _ = watchdog.tick(deadline);
        }
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].value, serde_json::json!({"event": [true]}));
    }
    #[test]
    fn shared_helper_hub_refcounts_subscribers() {
        let first = subscribe_tablet_helper(|_| {});
        let second = subscribe_tablet_helper(|_| {});
        assert_eq!(hub().lock().unwrap().subscribers.len(), 2);
        drop(first);
        assert_eq!(hub().lock().unwrap().subscribers.len(), 1);
        drop(second);
        assert!(hub().lock().unwrap().subscribers.is_empty());
    }
}
