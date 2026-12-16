//! Deterministic timer queue used by the live runtime and headless tests.

use std::collections::BTreeMap;

/// Timer id returned by [`TimerQueue::schedule`].
pub type TimerId = u64;

/// Largest accepted timeout in milliseconds. A delay above this is clamped
/// before it reaches the scheduler.
pub const MAX_TIMER_MS: u64 = u32::MAX as u64;

/// Deadline-ordered timer queue over a monotonic millisecond clock.
#[derive(Debug, Clone, Default)]
pub struct TimerQueue {
    next_id: TimerId,
    entries: BTreeMap<(u64, TimerId), ()>,
    cancelled: Vec<TimerId>,
}

impl TimerQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Schedule a timer `delay_ms` after `now_ms`. A larger delay is clamped
    /// to [`MAX_TIMER_MS`].
    pub fn schedule(&mut self, now_ms: u64, delay_ms: u64) -> TimerId {
        self.next_id += 1;
        let id = self.next_id;
        let deadline = now_ms.saturating_add(delay_ms.min(MAX_TIMER_MS));
        self.entries.insert((deadline, id), ());
        id
    }

    /// Cancel a timer that has not fired yet.
    pub fn cancel(&mut self, id: TimerId) -> bool {
        let key = self
            .entries
            .keys()
            .find(|(_, entry_id)| *entry_id == id)
            .copied();
        match key {
            Some(key) => {
                self.entries.remove(&key);
                self.cancelled.push(id);
                true
            }
            None => false,
        }
    }

    /// Remove and return every timer due at `now_ms`, ordered by deadline and
    /// then by schedule order.
    pub fn take_due(&mut self, now_ms: u64) -> Vec<TimerId> {
        let due: Vec<(u64, TimerId)> = self
            .entries
            .keys()
            .take_while(|(deadline, _)| *deadline <= now_ms)
            .copied()
            .collect();
        for key in &due {
            self.entries.remove(key);
        }
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// Deadline of the next timer, if any.
    pub fn next_deadline(&self) -> Option<u64> {
        self.entries.keys().next().map(|(deadline, _)| *deadline)
    }

    /// Number of pending timers.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Ids cancelled since the queue was created.
    pub fn cancelled(&self) -> &[TimerId] {
        &self.cancelled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_fire_in_deadline_then_schedule_order() {
        let mut queue = TimerQueue::new();
        let first = queue.schedule(100, 50);
        let second = queue.schedule(100, 10);
        let third = queue.schedule(100, 10);
        assert_eq!(queue.next_deadline(), Some(110));
        assert_eq!(queue.take_due(109), Vec::<TimerId>::new());
        assert_eq!(queue.take_due(110), vec![second, third]);
        assert_eq!(queue.take_due(150), vec![first]);
        assert!(queue.is_empty());
    }

    #[test]
    fn overdue_delay_is_clamped_to_u32_milliseconds() {
        let mut queue = TimerQueue::new();
        let id = queue.schedule(10, u64::MAX);
        assert_eq!(queue.next_deadline(), Some(10 + MAX_TIMER_MS));
        assert!(queue.take_due(10 + MAX_TIMER_MS - 1).is_empty());
        assert_eq!(queue.take_due(10 + MAX_TIMER_MS), vec![id]);
    }

    #[test]
    fn cancel_removes_pending_timer() {
        let mut queue = TimerQueue::new();
        let id = queue.schedule(0, 10);
        assert!(queue.cancel(id));
        assert!(!queue.cancel(id));
        assert_eq!(queue.cancelled(), &[id]);
        assert!(queue.take_due(100).is_empty());
    }
}
