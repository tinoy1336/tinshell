//! Background directory enumeration, directory change polling and reload
//! debounce for browser windows.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use crate::fs::{DirEntry, ListError, friendly_error_for, list_dir_cancellable};

/// One completed listing request.
#[derive(Debug)]
pub struct ListingMessage {
    pub window_id: u64,
    pub generation: u64,
    pub dir: String,
    pub result: Result<Vec<DirEntry>, ListError>,
}

/// Shared queue for background listing results.
pub struct ListingHub {
    sender: Sender<ListingMessage>,
    receiver: Receiver<ListingMessage>,
}

impl Default for ListingHub {
    fn default() -> Self {
        Self::new()
    }
}

impl ListingHub {
    pub fn new() -> Self {
        let (sender, receiver) = channel();
        Self { sender, receiver }
    }

    /// Start one background listing. The returned flag cancels it early.
    pub fn start(
        &self,
        window_id: u64,
        generation: u64,
        dir: &str,
    ) -> Result<Arc<AtomicBool>, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let sender = self.sender.clone();
        let owned_dir = dir.to_string();
        let message_dir = owned_dir.clone();
        thread::Builder::new()
            .name("tinshell-files-list".to_string())
            .spawn(move || {
                let result = list_dir_cancellable(&owned_dir, &worker_cancel);
                let _ = sender.send(ListingMessage {
                    window_id,
                    generation,
                    dir: message_dir,
                    result,
                });
            })
            .map_err(|error| friendly_error_for(&error))?;
        Ok(cancel)
    }

    /// Collect every result finished since the last call.
    pub fn drain(&self) -> Vec<ListingMessage> {
        let mut messages = Vec::new();
        while let Ok(message) = self.receiver.try_recv() {
            messages.push(message);
        }
        messages
    }
}

/// Minimum delay between directory scans in milliseconds. A scan compares the
/// directory identity and each child's metadata so in-place writes, renames
/// and directory replacement all register without polling on every host tick.
pub const MONITOR_SCAN_INTERVAL_MS: u64 = 250;

fn timestamp_ns(seconds: i64, nanos: i64) -> i128 {
    i128::from(seconds) * 1_000_000_000 + i128::from(nanos)
}

/// Identity of the watched directory itself, including its inode so a
/// replacement directory at the same path counts as a change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DirIdentity {
    dev: u64,
    ino: u64,
    size: u64,
    mode: u32,
    modified_ns: i128,
    changed_ns: i128,
}

impl DirIdentity {
    fn from_meta(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mode: meta.mode(),
            modified_ns: timestamp_ns(meta.mtime(), meta.mtime_nsec()),
            changed_ns: timestamp_ns(meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChildIdentity {
    dev: u64,
    ino: u64,
    size: u64,
    mode: u32,
    modified_ns: i128,
    changed_ns: i128,
}

impl ChildIdentity {
    fn from_meta(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mode: meta.mode(),
            modified_ns: timestamp_ns(meta.mtime(), meta.mtime_nsec()),
            changed_ns: timestamp_ns(meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirSnapshot {
    identity: Option<DirIdentity>,
    children: BTreeMap<String, ChildIdentity>,
}

/// Poll-based directory watcher. The host calls [`DirectoryMonitor::changed`]
/// at its timer; scans are gated by [`MONITOR_SCAN_INTERVAL_MS`] so idle host
/// ticks do not stat the tree, and child metadata catches in-place writes that
/// leave the directory mtime unchanged. Replace with an inotify watch if the
/// workspace gains a safe crate for it.
#[derive(Debug, Clone)]
pub struct DirectoryMonitor {
    path: Option<String>,
    snapshot: Option<DirSnapshot>,
    interval_ms: u64,
    last_scan_ms: Option<u64>,
}

impl Default for DirectoryMonitor {
    fn default() -> Self {
        Self {
            path: None,
            snapshot: None,
            interval_ms: MONITOR_SCAN_INTERVAL_MS,
            last_scan_ms: None,
        }
    }
}

impl DirectoryMonitor {
    pub fn new(path: &str) -> Self {
        let mut monitor = Self {
            path: Some(path.to_string()),
            ..Self::default()
        };
        monitor.snapshot = monitor.read_snapshot();
        monitor
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Next scan deadline for the host loop, while a path is watched.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.path.as_ref()?;
        self.last_scan_ms
            .map(|last| last.saturating_add(self.interval_ms))
    }

    fn read_snapshot(&self) -> Option<DirSnapshot> {
        let path = self.path.as_deref()?;
        let meta = fs::metadata(path).ok()?;
        let identity = Some(DirIdentity::from_meta(&meta));
        let mut children = BTreeMap::new();
        if let Ok(read) = fs::read_dir(path) {
            for entry in read {
                let Ok(entry) = entry else {
                    continue;
                };
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "." || name == ".." {
                    continue;
                }
                let Ok(child_meta) = fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                children.insert(name, ChildIdentity::from_meta(&child_meta));
            }
        }
        Some(DirSnapshot { identity, children })
    }

    /// True when the watched directory changed since the last scan. Calls
    /// inside the scan interval return false without touching the filesystem.
    pub fn changed(&mut self, now_ms: u64) -> bool {
        if self.path.is_none() {
            return false;
        }
        if let Some(last) = self.last_scan_ms
            && now_ms.saturating_sub(last) < self.interval_ms
        {
            return false;
        }
        let current = self.read_snapshot();
        let changed = current != self.snapshot;
        self.snapshot = current;
        self.last_scan_ms = Some(now_ms);
        changed
    }

    pub fn cancel(&mut self) {
        self.path = None;
        self.snapshot = None;
        self.last_scan_ms = None;
    }
}

/// Reload timer driven by the host clock in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReloadDebounce {
    deadline_ms: Option<u64>,
    pub delay_ms: u64,
}

impl ReloadDebounce {
    pub fn new(delay_ms: u64) -> Self {
        Self {
            deadline_ms: None,
            delay_ms,
        }
    }

    /// Replace any pending deadline with one `delay_ms` from `now_ms`.
    pub fn schedule(&mut self, now_ms: u64) {
        self.deadline_ms = Some(now_ms.saturating_add(self.delay_ms));
    }

    pub fn deadline(&self) -> Option<u64> {
        self.deadline_ms
    }

    pub fn cancel(&mut self) {
        self.deadline_ms = None;
    }

    /// True once the pending reload is due; consumes the deadline.
    pub fn due(&mut self, now_ms: u64) -> bool {
        match self.deadline_ms {
            Some(deadline) if now_ms >= deadline => {
                self.deadline_ms = None;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-listing-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn background_listing_returns_entries_and_cancelled_jobs_report_cancel() {
        let dir = scratch("async");
        fs::write(dir.join("alpha.txt"), b"a").unwrap();
        let hub = ListingHub::new();
        let path = dir.to_string_lossy().into_owned();
        let cancel = hub.start(1, 7, &path).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut message = None;
        while Instant::now() < deadline {
            if let Some(found) = hub.drain().into_iter().next() {
                message = Some(found);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let message = message.expect("listing result");
        assert_eq!(message.window_id, 1);
        assert_eq!(message.generation, 7);
        assert_eq!(message.dir, path);
        assert!(!cancel.load(Ordering::Relaxed));
        let entries = message.result.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "alpha.txt");

        let cancelled = hub.start(1, 8, &path).unwrap();
        cancelled.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut result = None;
        while Instant::now() < deadline {
            if let Some(found) = hub.drain().into_iter().next() {
                result = Some(found.result);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(result.unwrap(), Err(ListError::Cancelled));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn monitor_reports_create_delete_rename_and_in_place_writes() {
        let dir = scratch("monitor");
        let work = dir.join("work");
        fs::create_dir_all(&work).unwrap();
        let path = work.to_string_lossy().into_owned();
        let mut monitor = DirectoryMonitor::new(&path);
        assert!(!monitor.changed(0));
        assert!(!monitor.changed(100));
        assert_eq!(monitor.next_deadline_ms(), Some(MONITOR_SCAN_INTERVAL_MS));

        fs::write(work.join("alpha.txt"), b"a").unwrap();
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS));
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 2));

        let dir_mtime_before = fs::metadata(&work).unwrap().modified().unwrap();
        fs::write(work.join("alpha.txt"), b"alpha grew in place").unwrap();
        let dir_mtime_after = fs::metadata(&work).unwrap().modified().unwrap();
        assert_eq!(
            dir_mtime_before, dir_mtime_after,
            "in-place write must not change the directory mtime"
        );
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS * 3));
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 4));

        fs::rename(work.join("alpha.txt"), work.join("beta.txt")).unwrap();
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS * 5));
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 6));

        fs::remove_file(work.join("beta.txt")).unwrap();
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS * 7));
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 8));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn monitor_detects_directory_replacement_and_cancel_stops_it() {
        let dir = scratch("monitor-replace");
        let work = dir.join("work");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("old.txt"), b"old").unwrap();
        let path = work.to_string_lossy().into_owned();
        let mut monitor = DirectoryMonitor::new(&path);
        assert!(!monitor.changed(0));

        let moved = dir.join("work-old");
        fs::rename(&work, &moved).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("new.txt"), b"new").unwrap();
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS));
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 2));

        fs::write(work.join("second.txt"), b"second").unwrap();
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS * 3));
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 4));

        monitor.cancel();
        assert!(!monitor.changed(MONITOR_SCAN_INTERVAL_MS * 5));
        assert_eq!(monitor.path(), None);
        assert_eq!(monitor.next_deadline_ms(), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn monitor_scan_interval_bounds_idle_polling() {
        let dir = scratch("monitor-interval");
        let path = dir.to_string_lossy().into_owned();
        let mut monitor = DirectoryMonitor::new(&path);
        assert!(!monitor.changed(0));
        fs::write(dir.join("late.txt"), b"late").unwrap();
        for now in (25..MONITOR_SCAN_INTERVAL_MS).step_by(25) {
            assert!(
                !monitor.changed(now),
                "scan at {now} ran inside the interval"
            );
            assert_eq!(monitor.next_deadline_ms(), Some(MONITOR_SCAN_INTERVAL_MS));
        }
        assert!(monitor.changed(MONITOR_SCAN_INTERVAL_MS));
        assert_eq!(
            monitor.next_deadline_ms(),
            Some(MONITOR_SCAN_INTERVAL_MS * 2)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn debounce_replaces_pending_deadline_and_fires_once() {
        let mut debounce = ReloadDebounce::new(300);
        assert!(!debounce.due(1000));
        debounce.schedule(1000);
        assert_eq!(debounce.deadline(), Some(1300));
        debounce.schedule(1100);
        assert_eq!(debounce.deadline(), Some(1400));
        assert!(!debounce.due(1399));
        assert!(debounce.due(1400));
        assert!(!debounce.due(1500));
        debounce.schedule(2000);
        debounce.cancel();
        assert!(!debounce.due(3000));
    }
}
