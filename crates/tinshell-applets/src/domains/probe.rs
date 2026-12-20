//! Asynchronous cached probes for OS commands that can block the host loop.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct ProbeState<T> {
    value: Option<T>,
    requested: bool,
    last_request: Option<Instant>,
    completed: bool,
    closed: bool,
}

/// One background probe fetch loop with a cached last value.
pub struct AsyncProbe<T> {
    shared: Arc<(Mutex<ProbeState<T>>, Condvar)>,
}

impl<T: Clone + Send + 'static> AsyncProbe<T> {
    /// Start one worker thread that fetches values on request.
    pub fn new(name: &str, mut fetch: impl FnMut() -> T + Send + 'static) -> Self {
        let shared = Arc::new((
            Mutex::new(ProbeState {
                value: None,
                requested: false,
                last_request: None,
                completed: false,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                loop {
                    let mut state = worker.0.lock().unwrap();
                    while !state.requested && !state.closed {
                        state = worker.1.wait(state).unwrap();
                    }
                    if state.closed {
                        break;
                    }
                    state.requested = false;
                    drop(state);
                    let value =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut fetch)).ok();
                    let mut state = worker.0.lock().unwrap();
                    if let Some(value) = value {
                        state.value = Some(value);
                        state.completed = true;
                    }
                }
            });
        Self { shared }
    }

    /// Return the cached value and request a refresh when it is older than `min_interval`.
    pub fn get(&self, min_interval: Duration) -> Option<T> {
        let mut state = self.shared.0.lock().unwrap();
        let now = Instant::now();
        let stale = state
            .last_request
            .is_none_or(|last| now.saturating_duration_since(last) >= min_interval);
        if stale && !state.requested {
            state.requested = true;
            state.last_request = Some(now);
            self.shared.1.notify_one();
        }
        state.value.clone()
    }

    /// Return the cached value without scheduling a refresh.
    pub fn cached(&self) -> Option<T> {
        self.shared.0.lock().unwrap().value.clone()
    }

    /// Replace the cached value after a successful local write.
    pub fn set_cached(&self, value: T) {
        self.shared.0.lock().unwrap().value = Some(value);
    }

    /// True once after a background fetch completes with a value.
    pub fn take_completed(&self) -> bool {
        std::mem::take(&mut self.shared.0.lock().unwrap().completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    #[test]
    fn probe_coalesces_requests_and_returns_cached_value() {
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let calls = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::clone(&calls);
        let probe = AsyncProbe::new("probe-test", move || {
            call_count.fetch_add(1, Ordering::SeqCst);
            let guard = wait.lock().unwrap();
            let _ = guard.recv();
            42u32
        });
        assert_eq!(probe.cached(), None);
        assert_eq!(probe.get(Duration::ZERO), None);
        assert_eq!(probe.get(Duration::ZERO), None);
        let deadline = Instant::now() + Duration::from_secs(2);
        while calls.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.cached().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(probe.cached(), Some(42));
        assert!(probe.take_completed());
        assert!(!probe.take_completed());
        assert_eq!(probe.get(Duration::from_secs(60)), Some(42));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn slow_fetch_returns_immediately_and_delivers_later() {
        let probe = AsyncProbe::new("slow-probe", || {
            std::thread::sleep(Duration::from_millis(120));
            "ready"
        });
        let started = Instant::now();
        assert_eq!(probe.get(Duration::ZERO), None);
        assert!(started.elapsed() < Duration::from_millis(60));
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.cached().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(probe.cached(), Some("ready"));
        assert!(probe.take_completed());
    }
}
