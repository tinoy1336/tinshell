//! Tablet-mode watchdog and helper ingestion.

use std::fs;
use std::path::Path;

/// Debounce before reporting entering tablet mode.
pub const TABLET_DEBOUNCE_MS: u64 = 500;

/// Watchdog fallback when accelerometer readings are untrusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabletFallback {
    #[default]
    SwitchOnly,
    NeverEnter,
}

/// Session-scoped manual tablet override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabletOverride {
    #[default]
    Auto,
    On,
    Off,
}

impl TabletOverride {
    pub fn as_str(self) -> &'static str {
        match self {
            TabletOverride::Auto => "auto",
            TabletOverride::On => "on",
            TabletOverride::Off => "off",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "auto" => Some(TabletOverride::Auto),
            "on" => Some(TabletOverride::On),
            "off" => Some(TabletOverride::Off),
            _ => None,
        }
    }
}

/// One parsed helper line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperReading {
    pub sw: bool,
    pub trusted: bool,
    pub tilted: bool,
    pub lu: bool,
}

/// Introspection snapshot of watchdog state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabletSnapshot {
    pub override_value: TabletOverride,
    pub switch: bool,
    pub trusted: bool,
    pub tilted: bool,
    pub lu: bool,
    pub tablet: bool,
}

type TabletListener = Box<dyn FnMut(bool)>;

/// Per-instance tablet state machine.
pub struct TabletWatchdog {
    fallback: TabletFallback,
    manual: TabletOverride,
    tablet_switch: bool,
    accel_trusted: bool,
    tilted: bool,
    landscape_upright: bool,
    tablet: bool,
    listeners: Vec<(usize, TabletListener)>,
    next_listener: usize,
    last_notified: Option<bool>,
    debounce_deadline: Option<u64>,
}

impl TabletWatchdog {
    pub fn new(fallback: TabletFallback) -> Self {
        Self {
            fallback,
            manual: TabletOverride::Auto,
            tablet_switch: false,
            accel_trusted: false,
            tilted: false,
            landscape_upright: false,
            tablet: false,
            listeners: Vec::new(),
            next_listener: 1,
            last_notified: None,
            debounce_deadline: None,
        }
    }

    /// Effective tablet state; the manual override wins over the latch.
    pub fn effective_tablet(&self) -> bool {
        match self.manual {
            TabletOverride::On => true,
            TabletOverride::Off => false,
            TabletOverride::Auto => self.tablet,
        }
    }

    pub fn state(&self) -> TabletSnapshot {
        TabletSnapshot {
            override_value: self.manual,
            switch: self.tablet_switch,
            trusted: self.accel_trusted,
            tilted: self.tilted,
            lu: self.landscape_upright,
            tablet: self.tablet,
        }
    }

    /// Pending debounce deadline, if any.
    pub fn next_deadline(&self) -> Option<u64> {
        self.debounce_deadline
    }

    /// Subscribe to effective-state edges. The listener is called once with
    /// the current value at subscribe time. Returns a token for removal.
    pub fn subscribe(&mut self, mut listener: impl FnMut(bool) + 'static) -> usize {
        let token = self.next_listener;
        self.next_listener += 1;
        listener(self.effective_tablet());
        self.listeners.push((token, Box::new(listener)));
        token
    }

    /// Remove a listener by its subscribe token.
    pub fn unsubscribe(&mut self, token: usize) {
        self.listeners.retain(|(id, _)| *id != token);
    }

    /// Set the session-scoped manual override and notify on change.
    pub fn set_override(&mut self, now_ms: u64, value: TabletOverride) {
        self.manual = value;
        self.notify_if_changed(now_ms);
    }

    /// Feed one helper reading.
    pub fn apply_state(&mut self, now_ms: u64, sw: bool, trusted: bool, tilted: bool, lu: bool) {
        self.tablet_switch = sw;
        self.accel_trusted = trusted;
        self.tilted = tilted;
        self.landscape_upright = lu;
        self.latch();
        self.notify_if_changed(now_ms);
    }

    /// Parse and feed one helper line. Malformed lines are ignored.
    pub fn apply_line(&mut self, now_ms: u64, line: &str) -> bool {
        let Some(reading) = parse_helper_line(line) else {
            return false;
        };
        self.apply_state(
            now_ms,
            reading.sw,
            reading.trusted,
            reading.tilted,
            reading.lu,
        );
        true
    }

    /// Commit a debounced tablet-on edge when due.
    pub fn tick(&mut self, now_ms: u64) {
        let Some(deadline) = self.debounce_deadline else {
            return;
        };
        if now_ms < deadline {
            return;
        }
        self.debounce_deadline = None;
        if self.effective_tablet() {
            self.last_notified = Some(true);
            self.fire(true);
        }
    }

    fn latch(&mut self) {
        if self.manual != TabletOverride::Auto {
            return;
        }
        if self.accel_trusted {
            if !self.tablet && self.tablet_switch && self.tilted {
                self.tablet = true;
            } else if self.tablet && !self.tablet_switch && self.landscape_upright {
                self.tablet = false;
            }
        } else if self.fallback == TabletFallback::SwitchOnly {
            self.tablet = self.tablet_switch;
        }
    }

    fn notify_if_changed(&mut self, now_ms: u64) {
        let current = self.effective_tablet();
        if self.last_notified == Some(current) {
            self.debounce_deadline = None;
            return;
        }
        if current {
            if self.debounce_deadline.is_some() {
                return;
            }
            self.debounce_deadline = Some(now_ms.saturating_add(TABLET_DEBOUNCE_MS));
        } else {
            self.debounce_deadline = None;
            self.last_notified = Some(false);
            self.fire(false);
        }
    }

    fn fire(&mut self, value: bool) {
        for (_, listener) in &mut self.listeners {
            listener(value);
        }
    }
}

/// Parse one `SW:x TRUST:x TILT:x LU:x` helper line.
pub fn parse_helper_line(line: &str) -> Option<HelperReading> {
    let trimmed = line.trim();
    let mut parts = trimmed.split(' ');
    let sw = parse_flag_token(parts.next()?, "SW:")?;
    let trusted = parse_flag_token(parts.next()?, "TRUST:")?;
    let tilted = parse_flag_token(parts.next()?, "TILT:")?;
    let lu = parse_flag_token(parts.next()?, "LU:")?;
    if parts.next().is_some() {
        return None;
    }
    Some(HelperReading {
        sw,
        trusted,
        tilted,
        lu,
    })
}

fn parse_flag_token(token: &str, prefix: &str) -> Option<bool> {
    let rest = token.strip_prefix(prefix)?;
    match rest {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Parse `/proc/bus/input/devices` text for the Asus switch event node.
pub fn probe_switch_device_from(text: &str) -> String {
    for block in text.split("\n\n") {
        if !block.contains("Name=\"Asus WMI hotkeys\"") {
            continue;
        }
        for line in block.lines() {
            let Some((_, rest)) = line.split_once("Handlers=") else {
                continue;
            };
            for token in rest.split_whitespace() {
                if let Some(event) = extract_event_node(token) {
                    return format!("/dev/input/{event}");
                }
            }
        }
    }
    "/dev/input/event15".to_string()
}

fn extract_event_node(token: &str) -> Option<&str> {
    let rest = token.strip_prefix("event")?;
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(token)
}

/// Resolve the switch event device from the live input list.
pub fn probe_switch_device() -> String {
    match fs::read_to_string("/proc/bus/input/devices") {
        Ok(text) => probe_switch_device_from(&text),
        Err(_) => "/dev/input/event15".to_string(),
    }
}

/// Find the accelerometer device name under an iio devices directory.
pub fn find_accel_device_in(root: &Path) -> String {
    let Ok(entries) = fs::read_dir(root) else {
        return "iio:device2".to_string();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    for name in &names {
        let path = root.join(name).join("name");
        if let Ok(contents) = fs::read_to_string(path)
            && contents.trim() == "accel_3d"
        {
            return name.clone();
        }
    }
    for name in &names {
        if root.join(name).join("in_accel_x_raw").exists() {
            return name.clone();
        }
    }
    "iio:device2".to_string()
}

/// Resolve the accelerometer device from the live iio tree.
pub fn find_accel_device() -> String {
    find_accel_device_in(Path::new("/sys/bus/iio/devices"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn log() -> (Rc<RefCell<Vec<bool>>>, impl FnMut(bool) + 'static) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&events);
        (events, move |value| sink.borrow_mut().push(value))
    }

    #[test]
    fn parse_helper_line_accepts_exact_shape_only() {
        assert_eq!(
            parse_helper_line("SW:1 TRUST:1 TILT:1 LU:0"),
            Some(HelperReading {
                sw: true,
                trusted: true,
                tilted: true,
                lu: false
            })
        );
        assert_eq!(
            parse_helper_line("  SW:0 TRUST:1 TILT:0 LU:1 \n"),
            Some(HelperReading {
                sw: false,
                trusted: true,
                tilted: false,
                lu: true
            })
        );
        assert_eq!(parse_helper_line("SW:2 TRUST:1 TILT:0 LU:1"), None);
        assert_eq!(parse_helper_line("SW:1 TRUST:1 TILT:0"), None);
        assert_eq!(parse_helper_line("SW:1 TRUST:1 TILT:0 LU:1 X"), None);
        assert_eq!(parse_helper_line("garbage"), None);
    }

    #[test]
    fn probe_switch_device_reads_asus_handler_else_default() {
        let text = "I: Bus=0019\nN: Name=\"Asus WMI hotkeys\"\nH: Handlers=rfkill event7\n\nI: Bus=0003\nN: Name=\"Keyboard\"\nH: Handlers=kbd event1\n";
        assert_eq!(probe_switch_device_from(text), "/dev/input/event7");
        assert_eq!(
            probe_switch_device_from("Name=\"Other\""),
            "/dev/input/event15"
        );
    }

    #[test]
    fn find_accel_device_prefers_named_then_raw_then_default() {
        let root =
            std::env::temp_dir().join(format!("tinshell-keyboard-iio-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("iio:device0")).unwrap();
        fs::create_dir_all(root.join("iio:device3")).unwrap();
        fs::write(root.join("iio:device0").join("in_accel_x_raw"), "0").unwrap();
        fs::write(root.join("iio:device3").join("name"), "accel_3d\n").unwrap();
        assert_eq!(find_accel_device_in(&root), "iio:device3");
        fs::remove_file(root.join("iio:device3").join("name")).unwrap();
        assert_eq!(find_accel_device_in(&root), "iio:device0");
        let _ = fs::remove_dir_all(&root);
        assert_eq!(find_accel_device_in(&root), "iio:device2");
    }

    #[test]
    fn watchdog_latches_enter_debounces_and_exits_immediately() {
        let mut wd = TabletWatchdog::new(TabletFallback::NeverEnter);
        let (events, listener) = log();
        let token = wd.subscribe(listener);
        assert_eq!(*events.borrow(), vec![false]);
        wd.apply_state(0, true, true, true, false);
        assert!(wd.state().tablet);
        assert!(wd.effective_tablet());
        assert_eq!(wd.next_deadline(), Some(500));
        assert_eq!(*events.borrow(), vec![false]);
        wd.tick(499);
        assert_eq!(*events.borrow(), vec![false]);
        wd.tick(500);
        assert_eq!(*events.borrow(), vec![false, true]);
        wd.apply_state(600, false, true, false, false);
        assert!(wd.effective_tablet());
        assert_eq!(*events.borrow(), vec![false, true]);
        wd.apply_state(700, false, true, false, true);
        assert!(!wd.effective_tablet());
        assert_eq!(*events.borrow(), vec![false, true, false]);
        wd.unsubscribe(token);
        wd.set_override(800, TabletOverride::On);
        assert!(wd.effective_tablet());
        wd.tick(1300);
        assert_eq!(wd.state().override_value, TabletOverride::On);
    }

    #[test]
    fn watchdog_never_enters_on_untrusted_accel_but_switch_only_follows_it() {
        let mut never = TabletWatchdog::new(TabletFallback::NeverEnter);
        never.apply_state(0, true, false, true, false);
        assert!(!never.effective_tablet());
        never.set_override(0, TabletOverride::On);
        assert!(never.effective_tablet());
        never.set_override(0, TabletOverride::Auto);
        assert!(!never.effective_tablet());

        let mut switch_only = TabletWatchdog::new(TabletFallback::SwitchOnly);
        switch_only.apply_state(0, true, false, true, false);
        assert!(switch_only.effective_tablet());
        switch_only.tick(500);
        switch_only.apply_state(600, false, false, false, false);
        assert!(!switch_only.effective_tablet());
    }

    #[test]
    fn override_change_cancels_pending_enter_debounce() {
        let mut wd = TabletWatchdog::new(TabletFallback::NeverEnter);
        let (events, listener) = log();
        wd.subscribe(listener);
        wd.set_override(0, TabletOverride::On);
        assert_eq!(wd.next_deadline(), Some(500));
        wd.set_override(100, TabletOverride::Off);
        assert_eq!(wd.next_deadline(), None);
        assert_eq!(*events.borrow(), vec![false, false]);
        wd.tick(500);
        assert_eq!(*events.borrow(), vec![false, false]);
    }
}
