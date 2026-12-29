//! Minimal Linux inotify path watcher with bounded waits.
//! Watches the target's parent directory for events naming the target entry so
//! atomic rename writes, direct writes and creat/delete are observed.

#![allow(unsafe_code)]

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// A watch on one path's parent directory for changes affecting that entry.
pub struct PathWatch {
    fd: OwnedFd,
    name: Vec<u8>,
}

impl PathWatch {
    /// Install an inotify watch for `path`. Returns None when inotify is
    /// unavailable or the parent directory cannot be watched.
    pub fn new(path: &Path) -> Option<Self> {
        let file_name = path.file_name()?.as_bytes().to_vec();
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent_c = CString::new(parent.as_os_str().as_bytes()).ok()?;
        // SAFETY: inotify_init1 returns a fresh descriptor or -1; flags are constants.
        let raw_fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if raw_fd < 0 {
            return None;
        }
        // SAFETY: raw_fd is a valid descriptor owned exclusively by this value.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let mask = libc::IN_CLOSE_WRITE
            | libc::IN_MODIFY
            | libc::IN_MOVED_TO
            | libc::IN_MOVED_FROM
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_ATTRIB
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF;
        // SAFETY: fd is a live inotify descriptor and parent_c is a valid C string.
        let watch = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), parent_c.as_ptr(), mask) };
        if watch < 0 {
            return None;
        }
        Some(Self {
            fd,
            name: file_name,
        })
    }

    /// Wait up to `timeout` for a change affecting the watched path.
    /// Returns false on timeout, interruption or watch error.
    pub fn wait(&self, timeout: Option<Duration>) -> bool {
        let deadline = timeout.map(|duration| Instant::now() + duration);
        loop {
            let wait_ms = match deadline {
                None => -1,
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        0
                    } else {
                        let remaining = deadline.saturating_duration_since(now);
                        remaining.as_millis().min(i32::MAX as u128) as i32
                    }
                }
            };
            let mut descriptor = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: descriptor is one initialized pollfd backed by the live watch fd.
            let ready = unsafe { libc::poll(&mut descriptor, 1, wait_ms) };
            if ready < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return false;
            }
            if ready == 0 {
                return false;
            }
            if self.drain_events() {
                return true;
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return false;
            }
        }
    }

    fn drain_events(&self) -> bool {
        let mut matched = false;
        let mut buffer = [0u8; 4096];
        loop {
            // SAFETY: buffer is a writable stack array and the fd is the live inotify watch.
            let count = unsafe {
                libc::read(
                    self.fd.as_raw_fd(),
                    buffer.as_mut_ptr().cast::<libc::c_void>(),
                    buffer.len(),
                )
            };
            if count <= 0 {
                break;
            }
            let count = count as usize;
            let header = std::mem::size_of::<libc::inotify_event>();
            let mut offset = 0usize;
            while offset + header <= count {
                // SAFETY: offset + header <= count bounds the event header in buffer.
                let event = unsafe {
                    std::ptr::read_unaligned(
                        buffer.as_ptr().add(offset).cast::<libc::inotify_event>(),
                    )
                };
                let name_len = event.len as usize;
                let name_start = offset + header;
                let name_end = name_start.saturating_add(name_len).min(count);
                let raw_name = &buffer[name_start..name_end];
                let name = raw_name.split(|byte| *byte == 0).next().unwrap_or(&[]);
                let structural = event.mask
                    & (libc::IN_Q_OVERFLOW
                        | libc::IN_IGNORED
                        | libc::IN_DELETE_SELF
                        | libc::IN_MOVE_SELF)
                    != 0;
                if structural || name == self.name.as_slice() {
                    matched = true;
                }
                offset = name_start.saturating_add(name_len);
            }
        }
        matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tinshell_test_support::ShortTempDir;

    #[test]
    fn wait_times_out_when_untouched_and_ignores_sibling_entries() {
        let dir = ShortTempDir::new("path-watch-idle");
        let target = dir.join("state.json");
        let sibling = dir.join("other.json");
        fs::write(&target, b"one").unwrap();
        let watch = PathWatch::new(&target).expect("inotify watch");
        assert!(!watch.wait(Some(Duration::from_millis(40))));
        fs::write(&sibling, b"other").unwrap();
        assert!(!watch.wait(Some(Duration::from_millis(60))));
    }

    #[test]
    fn wait_wakes_for_direct_write_rename_and_creation() {
        let dir = ShortTempDir::new("path-watch-change");
        let target = dir.join("state.json");
        let watch = PathWatch::new(&target).expect("inotify watch");
        fs::write(&target, b"one").unwrap();
        assert!(watch.wait(Some(Duration::from_secs(1))));
        let temp = dir.join("state.json.tmp");
        fs::write(&temp, b"two").unwrap();
        fs::rename(&temp, &target).unwrap();
        assert!(watch.wait(Some(Duration::from_secs(1))));
    }
}
