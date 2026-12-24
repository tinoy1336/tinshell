//! App callback hooks driven by the shared service loop.

use std::time::Duration;

type PollFn<S> = Box<dyn FnMut(&mut S)>;
type DeadlineFn<S> = Box<dyn FnMut(&S) -> Option<u64>>;
type TickFn<S> = Box<dyn FnMut(&mut S, u64)>;
type LoadedAppsFn<S> = Box<dyn FnMut(&S) -> Vec<String>>;

/// Callbacks an app attaches to [`crate::Service`] for its daemons, capture
/// polling and deadline-driven timers.
pub struct ServiceHooks<S> {
    pub(crate) poll: Option<PollFn<S>>,
    pub(crate) deadline: Option<DeadlineFn<S>>,
    pub(crate) tick: Option<TickFn<S>>,
    pub(crate) loaded_apps: Option<LoadedAppsFn<S>>,
}

impl<S> Default for ServiceHooks<S> {
    fn default() -> Self {
        Self {
            poll: None,
            deadline: None,
            tick: None,
            loaded_apps: None,
        }
    }
}

impl<S> ServiceHooks<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Non-blocking poll for app-owned services and watchers. Runs once per
    /// service loop before the runtime wait.
    pub fn with_poll(mut self, poll: impl FnMut(&mut S) + 'static) -> Self {
        self.poll = Some(Box::new(poll));
        self
    }

    /// Next deadline in monotonic milliseconds. The service caps its runtime
    /// wait so the loop wakes in time for the timer.
    pub fn with_deadline(mut self, deadline: impl FnMut(&S) -> Option<u64> + 'static) -> Self {
        self.deadline = Some(Box::new(deadline));
        self
    }

    /// Tick callback run after each poll with the runtime's monotonic clock.
    pub fn with_tick(mut self, tick: impl FnMut(&mut S, u64) + 'static) -> Self {
        self.tick = Some(Box::new(tick));
        self
    }

    /// Loaded lazy app names reported by `lazy status` and `LazyStatus`.
    pub fn with_loaded_apps(mut self, loaded: impl FnMut(&S) -> Vec<String> + 'static) -> Self {
        self.loaded_apps = Some(Box::new(loaded));
        self
    }

    pub(crate) fn poll_services(&mut self, state: &mut S) {
        if let Some(poll) = &mut self.poll {
            poll(state);
        }
    }

    pub(crate) fn next_deadline(&mut self, state: &S) -> Option<u64> {
        self.deadline.as_mut().and_then(|deadline| deadline(state))
    }

    pub(crate) fn tick(&mut self, state: &mut S, now_ms: u64) {
        if let Some(tick) = &mut self.tick {
            tick(state, now_ms);
        }
    }

    pub(crate) fn loaded_apps(&mut self, state: &S) -> Vec<String> {
        self.loaded_apps
            .as_mut()
            .map(|loaded| loaded(state))
            .unwrap_or_default()
    }

    pub(crate) fn cap_timeout(
        &mut self,
        state: &S,
        timeout: Option<Duration>,
        now_ms: u64,
    ) -> Option<Duration> {
        if timeout == Some(Duration::ZERO) {
            return timeout;
        }
        let Some(deadline) = self.next_deadline(state) else {
            return timeout;
        };
        let remaining = Duration::from_millis(deadline.saturating_sub(now_ms));
        Some(match timeout {
            Some(requested) => requested.min(remaining),
            None => remaining,
        })
    }
}
