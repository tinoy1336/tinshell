//! Asynchronous cached probes for OS commands that can block the host loop.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::events::WakeFlag;

fn lock_state<T>(mutex: &Mutex<ProbeState<T>>) -> MutexGuard<'_, ProbeState<T>> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct ProbeState<T> {
    value: Option<T>,
    requested: bool,
    generation: u64,
    last_request: Option<Instant>,
    completed: bool,
    closed: bool,
    wake: Option<WakeFlag>,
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
                generation: 0,
                last_request: None,
                completed: false,
                closed: false,
                wake: None,
            }),
            Condvar::new(),
        ));
        let worker = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                loop {
                    let mut state = lock_state(&worker.0);
                    while !state.requested && !state.closed {
                        state = worker
                            .1
                            .wait(state)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    if state.closed {
                        break;
                    }
                    let generation = state.generation;
                    state.requested = false;
                    drop(state);
                    let value =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut fetch)).ok();
                    let mut state = lock_state(&worker.0);
                    if state.generation == generation
                        && let Some(value) = value
                    {
                        state.value = Some(value);
                        state.completed = true;
                        if let Some(wake) = &state.wake {
                            wake.signal();
                        }
                    }
                }
            });
        Self { shared }
    }

    /// Return the cached value and request a refresh when it is older than `min_interval`.
    pub fn get(&self, min_interval: Duration) -> Option<T> {
        let mut state = lock_state(&self.shared.0);
        let now = Instant::now();
        let stale = state
            .last_request
            .is_none_or(|last| now.saturating_duration_since(last) >= min_interval);
        if stale && !state.requested {
            state.requested = true;
            state.generation = state.generation.wrapping_add(1);
            state.last_request = Some(now);
            self.shared.1.notify_one();
        }
        state.value.clone()
    }

    /// Request a fresh fetch without discarding an in-flight result. Repeated
    /// requests during one fetch coalesce into a follow-up fetch, so a burst of
    /// rapid changes keeps publishing values instead of starving the probe.
    pub fn request_refresh(&self) -> Option<T> {
        let mut state = lock_state(&self.shared.0);
        state.requested = true;
        state.last_request = Some(Instant::now());
        self.shared.1.notify_one();
        state.value.clone()
    }

    /// Request a fresh fetch even inside the polling interval. A fetch already
    /// in flight is discarded when it completes, so the next completed value
    /// reflects state at or after this request.
    pub fn request_now(&self) -> Option<T> {
        let mut state = lock_state(&self.shared.0);
        state.requested = true;
        state.generation = state.generation.wrapping_add(1);
        state.last_request = Some(Instant::now());
        state.completed = false;
        self.shared.1.notify_one();
        state.value.clone()
    }

    /// Return the cached value without scheduling a refresh.
    pub fn cached(&self) -> Option<T> {
        lock_state(&self.shared.0).value.clone()
    }

    /// Replace the cached value after a successful local write.
    pub fn set_cached(&self, value: T) {
        lock_state(&self.shared.0).value = Some(value);
    }

    /// Wake `flag` when a background fetch completes.
    pub fn set_wake(&self, flag: WakeFlag) {
        lock_state(&self.shared.0).wake = Some(flag);
    }

    /// True once after a background fetch completes with a value.
    pub fn take_completed(&self) -> bool {
        let mut state = lock_state(&self.shared.0);
        std::mem::take(&mut state.completed)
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
    fn request_now_discards_stale_inflight_result_and_refreshes() {
        let (first_tx, first_rx) = mpsc::channel();
        let (second_tx, second_rx) = mpsc::channel();
        let first_gate = Mutex::new(first_rx);
        let second_gate = Mutex::new(second_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::clone(&calls);
        let probe = AsyncProbe::new("probe-refresh", move || {
            let index = call_count.fetch_add(1, Ordering::SeqCst) + 1;
            if index == 1 {
                let guard = first_gate.lock().unwrap();
                let _ = guard.recv();
                "stale"
            } else {
                let guard = second_gate.lock().unwrap();
                let _ = guard.recv();
                "fresh"
            }
        });
        assert_eq!(probe.get(Duration::ZERO), None);
        let deadline = Instant::now() + Duration::from_secs(2);
        while calls.load(Ordering::SeqCst) < 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        assert_eq!(probe.request_now(), None);
        first_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while calls.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(probe.cached().is_none());
        assert!(!probe.take_completed());

        second_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.cached().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(probe.cached(), Some("fresh"));
        assert!(probe.take_completed());
    }

    #[test]
    fn refresh_requests_do_not_discard_inflight_fetch_and_follow_up() {
        use std::sync::atomic::AtomicUsize;
        let calls = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::clone(&calls);
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Mutex::new(release_rx);
        let probe = AsyncProbe::new("probe-refresh-burst", move || {
            let call = call_count.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = started_tx.send(call);
            let _ = release.lock().unwrap().recv();
            call
        });
        assert_eq!(probe.get(Duration::ZERO), None);
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)), Ok(1));
        for _ in 0..3 {
            assert_eq!(probe.request_refresh(), None);
        }
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.cached() != Some(1) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(probe.cached(), Some(1));
        assert!(probe.take_completed());
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)), Ok(2));
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.cached() != Some(2) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(probe.cached(), Some(2));
        assert!(probe.take_completed());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn poisoned_probe_lock_recovers_and_keeps_serving() {
        let probe = AsyncProbe::new("probe-poison", || 7u32);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = probe.shared.0.lock().unwrap();
            panic!("poison probe mutex");
        }));
        assert!(probe.shared.0.is_poisoned());
        probe.set_cached(11);
        assert_eq!(probe.cached(), Some(11));
        assert_eq!(probe.request_refresh(), Some(11));
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.cached() != Some(7) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(probe.cached(), Some(7));
        assert!(probe.take_completed());
        assert!(!probe.take_completed());
        assert_eq!(probe.request_now(), Some(7));
        assert_eq!(probe.get(Duration::from_secs(60)), Some(7));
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
