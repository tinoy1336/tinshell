//! Latest-value background commit worker for mutating OS domains.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

struct CommitState<T> {
    pending: Option<T>,
    closed: bool,
}

/// One background writer with a single in-flight job and a latest-value slot.
/// New submissions replace the pending value while a write is running.
pub struct LatestCommit<T> {
    shared: Arc<(Mutex<CommitState<T>>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl<T: Send + 'static> LatestCommit<T> {
    /// Start one worker thread that applies submitted values in order.
    pub fn new(name: &str, mut apply: impl FnMut(T) + Send + 'static) -> Self {
        let shared = Arc::new((
            Mutex::new(CommitState {
                pending: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker_state = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                loop {
                    let value = {
                        let mut state = worker_state.0.lock().unwrap();
                        while state.pending.is_none() && !state.closed {
                            state = worker_state.1.wait(state).unwrap();
                        }
                        if state.closed {
                            break;
                        }
                        state.pending.take().unwrap()
                    };
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply(value)));
                }
            })
            .ok();
        Self {
            shared,
            worker: Mutex::new(worker),
        }
    }

    /// Queue the latest desired value and return without waiting for apply.
    pub fn submit(&self, value: T) {
        let mut state = self.shared.0.lock().unwrap();
        if state.closed {
            return;
        }
        state.pending = Some(value);
        self.shared.1.notify_one();
    }
}

impl<T> Drop for LatestCommit<T> {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().closed = true;
        self.shared.1.notify_all();
        if let Ok(mut slot) = self.worker.lock()
            && let Some(handle) = slot.take()
        {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for worker");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn rapid_submits_coalesce_to_latest_with_single_in_flight_job() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Mutex::new(release_rx);
        let applied = Arc::new(Mutex::new(Vec::new()));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let applied_for_worker = Arc::clone(&applied);
        let active_for_worker = Arc::clone(&active);
        let max_for_worker = Arc::clone(&max_active);
        let commit = LatestCommit::new("latest-commit-test", move |value| {
            let now = active_for_worker.fetch_add(1, Ordering::SeqCst) + 1;
            max_for_worker.fetch_max(now, Ordering::SeqCst);
            if value == 1 {
                let _ = started_tx.send(());
                let _ = release.lock().unwrap().recv();
            }
            applied_for_worker.lock().unwrap().push(value);
            active_for_worker.fetch_sub(1, Ordering::SeqCst);
        });
        commit.submit(1);
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first apply started");
        let started = Instant::now();
        for value in 2..=100 {
            commit.submit(value);
        }
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "submits blocked on the in-flight apply"
        );
        release_tx.send(()).unwrap();
        wait_until(|| applied.lock().unwrap().len() == 2);
        assert_eq!(*applied.lock().unwrap(), vec![1, 100]);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_apply_does_not_stop_later_commits() {
        let calls = Arc::new(AtomicUsize::new(0));
        let applied = Arc::new(Mutex::new(Vec::new()));
        let calls_for_worker = Arc::clone(&calls);
        let applied_for_worker = Arc::clone(&applied);
        let commit = LatestCommit::new("failed-commit-test", move |value: u32| {
            if calls_for_worker.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("simulated write failure");
            }
            applied_for_worker.lock().unwrap().push(value);
        });
        commit.submit(7);
        wait_until(|| calls.load(Ordering::SeqCst) == 1);
        commit.submit(9);
        wait_until(|| applied.lock().unwrap().as_slice() == [9]);
    }
}
