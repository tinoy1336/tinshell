//! Background directory enumeration, directory change polling and reload
//! debounce for browser windows.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::UNIX_EPOCH;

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

/// Snapshot of a directory's identity used to detect entry changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DirFingerprint {
    modified_ns: u128,
    size: u64,
}

/// Poll-based directory watcher. The host calls [`DirectoryMonitor::changed`]
/// on its timer; an entry change updates the directory mtime and schedules a
/// debounced reload.
#[derive(Debug, Clone, Default)]
pub struct DirectoryMonitor {
    path: Option<String>,
    fingerprint: Option<DirFingerprint>,
}

impl DirectoryMonitor {
    pub fn new(path: &str) -> Self {
        let mut monitor = Self {
            path: Some(path.to_string()),
            fingerprint: None,
        };
        monitor.fingerprint = monitor.read_fingerprint();
        monitor
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    fn read_fingerprint(&self) -> Option<DirFingerprint> {
        let path = self.path.as_deref()?;
        let meta = fs::metadata(path).ok()?;
        let modified_ns = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        Some(DirFingerprint {
            modified_ns,
            size: meta.len(),
        })
    }

    /// True when the watched directory has changed since the last check.
    pub fn changed(&mut self) -> bool {
        let current = self.read_fingerprint();
        let changed = current != self.fingerprint;
        self.fingerprint = current;
        changed
    }

    pub fn cancel(&mut self) {
        self.path = None;
        self.fingerprint = None;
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
    fn monitor_reports_entry_changes_and_cancel_stops_it() {
        let dir = scratch("monitor");
        let path = dir.to_string_lossy().into_owned();
        let mut monitor = DirectoryMonitor::new(&path);
        assert!(!monitor.changed());
        fs::write(dir.join("new.txt"), b"new").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut seen = false;
        while Instant::now() < deadline {
            if monitor.changed() {
                seen = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(seen);
        monitor.cancel();
        assert!(!monitor.changed());
        assert_eq!(monitor.path(), None);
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
