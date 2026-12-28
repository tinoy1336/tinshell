//! Shared clockwise chase ring spinner state and drawing layer.
//!
//! One cycle fills a ring from 0 to 100 with a fixed tail, then rotates the
//! tail clockwise while the arc shrinks from 100 to 0, leaving an empty gap
//! that grows clockwise. A stop request finishes the current cycle empty.

use std::f64::consts::{FRAC_PI_2, TAU};

use tinshell_draw::{OverlapRing, Paint, RingLayer};

/// Default top start angle used by the applet rings.
pub const CHASE_BASE_ANGLE: f64 = -FRAC_PI_2;

/// Fallback half-sweep duration. The dock ring-fill retraction uses
/// `timing.pillAnim` (300 ms by default); one chase half uses that same sweep.
pub const DEFAULT_CHASE_SWEEP_MS: f64 = 300.0;

/// Which half of the head-to-tail chase is playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChasePhase {
    Filling,
    Emptying,
}

impl ChasePhase {
    pub fn tag(self) -> u8 {
        match self {
            ChasePhase::Filling => 0,
            ChasePhase::Emptying => 1,
        }
    }
}

/// Draw-ready frame for one chase spinner ring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChaseSpinnerFrame {
    pub value: f64,
    pub base_angle: f64,
    pub phase: ChasePhase,
}

/// Reusable chase ring state machine driven by host timestamps.
#[derive(Debug, Clone, PartialEq)]
pub struct ChaseSpinner {
    active: bool,
    start_ms: f64,
    half_ms: f64,
    stop_at_ms: Option<f64>,
    base_angle: f64,
}

impl Default for ChaseSpinner {
    fn default() -> Self {
        Self::new(CHASE_BASE_ANGLE)
    }
}

impl ChaseSpinner {
    pub fn new(base_angle: f64) -> Self {
        Self {
            active: false,
            start_ms: 0.0,
            half_ms: DEFAULT_CHASE_SWEEP_MS,
            stop_at_ms: None,
            base_angle,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn is_stopping(&self) -> bool {
        self.stop_at_ms.is_some()
    }

    pub fn base_angle(&self) -> f64 {
        self.base_angle
    }

    /// Start a looping chase at `now_ms`. A half sweep lasts `half_ms`; an
    /// invalid duration falls back to the shipped 300 ms ring-fill sweep.
    pub fn start(&mut self, now_ms: f64, half_ms: f64) {
        self.half_ms = if half_ms.is_finite() && half_ms > 0.0 {
            half_ms
        } else {
            DEFAULT_CHASE_SWEEP_MS
        };
        if self.active {
            if self.stop_at_ms.is_some() {
                self.start_ms = if now_ms.is_finite() { now_ms } else { 0.0 };
                self.stop_at_ms = None;
            }
            return;
        }
        self.active = true;
        self.start_ms = if now_ms.is_finite() { now_ms } else { 0.0 };
        self.stop_at_ms = None;
    }

    /// Stop after the current cycle finishes with the ring empty.
    pub fn request_stop(&mut self, now_ms: f64) {
        if !self.active || self.stop_at_ms.is_some() {
            return;
        }
        let now = if now_ms.is_finite() {
            now_ms.max(self.start_ms)
        } else {
            self.start_ms
        };
        let cycle = 2.0 * self.half_ms;
        let elapsed = (now - self.start_ms).max(0.0);
        let cycles_started = (elapsed / cycle).floor();
        let position = elapsed - cycles_started * cycle;
        let end = if elapsed <= 1e-6 {
            self.start_ms + cycle
        } else if position <= 1e-6 {
            now
        } else {
            self.start_ms + (cycles_started + 1.0) * cycle
        };
        self.stop_at_ms = Some(end.max(now));
    }

    /// Return true once a requested stop has completed the current cycle.
    pub fn advance(&mut self, now_ms: f64) -> bool {
        if !self.active {
            return false;
        }
        if self
            .stop_at_ms
            .is_some_and(|stop_at| now_ms.is_finite() && now_ms + 1e-6 >= stop_at)
        {
            self.active = false;
            self.stop_at_ms = None;
            return true;
        }
        false
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.stop_at_ms = None;
    }

    /// Current draw frame, or None before start, after stop, or at the empty
    /// end of a stopping cycle.
    pub fn sample(&self, now_ms: f64) -> Option<ChaseSpinnerFrame> {
        if !self.active {
            return None;
        }
        if self
            .stop_at_ms
            .is_some_and(|stop_at| now_ms.is_finite() && now_ms + 1e-6 >= stop_at)
        {
            return None;
        }
        let now = if now_ms.is_finite() {
            now_ms.max(self.start_ms)
        } else {
            self.start_ms
        };
        let cycle = 2.0 * self.half_ms;
        let elapsed = (now - self.start_ms).max(0.0);
        let position = elapsed % cycle;
        if position < self.half_ms {
            let t = (position / self.half_ms).clamp(0.0, 1.0);
            Some(ChaseSpinnerFrame {
                value: 100.0 * t,
                base_angle: self.base_angle,
                phase: ChasePhase::Filling,
            })
        } else {
            let t = ((position - self.half_ms) / self.half_ms).clamp(0.0, 1.0);
            Some(ChaseSpinnerFrame {
                value: 100.0 * (1.0 - t),
                base_angle: self.base_angle + TAU * t,
                phase: ChasePhase::Emptying,
            })
        }
    }

    /// Next animation frame deadline, clamped to a requested stop deadline.
    pub fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        if !self.active {
            return None;
        }
        if let Some(stop_at) = self.stop_at_ms
            && now_ms + 1e-6 >= stop_at
        {
            return Some(now_ms);
        }
        let next = if framerate.is_finite() && framerate > 0.0 {
            let interval = 1000.0 / framerate;
            let elapsed = (now_ms - self.start_ms).max(0.0);
            let steps = (elapsed / interval + 1e-9).floor() + 1.0;
            self.start_ms + steps * interval
        } else {
            now_ms + 1.0
        };
        Some(match self.stop_at_ms {
            Some(stop_at) => next.min(stop_at),
            None => next,
        })
    }
}

/// Build the shared inner ring layer for one chase frame.
pub fn chase_ring_layer(
    frame: ChaseSpinnerFrame,
    colour: Paint,
    radius_offset: f64,
    thickness: f64,
) -> RingLayer {
    RingLayer {
        rings: vec![OverlapRing {
            value: frame.value,
            colour,
            radius_offset: 0.0,
            thickness: None,
        }],
        radius_offset,
        thickness: Some(thickness),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn chase_fills_then_empties_clockwise_with_derived_sweep() {
        let mut spinner = ChaseSpinner::new(CHASE_BASE_ANGLE);
        spinner.start(1_000.0, 300.0);
        let fill_start = spinner.sample(1_000.0).unwrap();
        close(fill_start.value, 0.0);
        close(fill_start.base_angle, CHASE_BASE_ANGLE);
        assert_eq!(fill_start.phase, ChasePhase::Filling);

        let fill_mid = spinner.sample(1_150.0).unwrap();
        close(fill_mid.value, 50.0);
        close(fill_mid.base_angle, CHASE_BASE_ANGLE);
        assert_eq!(fill_mid.phase, ChasePhase::Filling);

        let fill_end = spinner.sample(1_300.0).unwrap();
        close(fill_end.value, 100.0);
        close(fill_end.base_angle, CHASE_BASE_ANGLE);
        assert_eq!(fill_end.phase, ChasePhase::Emptying);

        let empty_mid = spinner.sample(1_450.0).unwrap();
        close(empty_mid.value, 50.0);
        close(
            empty_mid.base_angle,
            CHASE_BASE_ANGLE + std::f64::consts::PI,
        );
        assert_eq!(empty_mid.phase, ChasePhase::Emptying);

        let empty_late = spinner.sample(1_599.0).unwrap();
        assert!(empty_late.value > 0.0 && empty_late.value < 1.0);
        assert!(empty_late.base_angle > CHASE_BASE_ANGLE + 3.0);

        let next_fill = spinner.sample(1_600.0).unwrap();
        close(next_fill.value, 0.0);
        close(next_fill.base_angle, CHASE_BASE_ANGLE);
        assert_eq!(next_fill.phase, ChasePhase::Filling);
    }

    #[test]
    fn chase_head_and_tail_direction_matches_clockwise_sweep() {
        let mut spinner = ChaseSpinner::new(CHASE_BASE_ANGLE);
        spinner.start(0.0, 300.0);
        let mut previous = spinner.sample(0.0).unwrap();
        for step in 1..=18 {
            let frame = spinner.sample(step as f64 * 16.6667).unwrap();
            if frame.phase == ChasePhase::Filling && previous.phase == ChasePhase::Filling {
                assert!(frame.value >= previous.value);
                close(frame.base_angle, previous.base_angle);
            }
            previous = frame;
        }
        let a = spinner.sample(300.0).unwrap();
        let b = spinner.sample(450.0).unwrap();
        let c = spinner.sample(599.0).unwrap();
        assert!(a.value > b.value && b.value > c.value, "arc shrinks");
        assert!(a.base_angle < b.base_angle && b.base_angle < c.base_angle);
        close(a.value, 100.0);
        close(a.base_angle, CHASE_BASE_ANGLE);
        assert!(a.base_angle < b.base_angle && b.base_angle < c.base_angle);
    }

    #[test]
    fn stop_request_finishes_current_cycle_empty_then_deactivates() {
        let mut spinner = ChaseSpinner::new(CHASE_BASE_ANGLE);
        spinner.start(0.0, 300.0);
        spinner.sample(100.0).unwrap();
        spinner.request_stop(100.0);
        assert!(spinner.is_stopping());
        assert!(!spinner.advance(200.0));
        assert!(spinner.sample(200.0).is_some());
        assert!(!spinner.advance(599.0));
        assert!(spinner.sample(599.0).is_some());
        assert!(spinner.advance(600.0));
        assert!(!spinner.is_active());
        assert!(spinner.sample(600.0).is_none());
        assert!(spinner.next_deadline_ms(600.0, 60.0).is_none());

        let mut second = ChaseSpinner::new(CHASE_BASE_ANGLE);
        second.start(0.0, 300.0);
        second.request_stop(350.0);
        assert!(!second.advance(599.0));
        assert!(second.advance(600.0));
        assert!(!second.is_active());

        let mut later_cycle = ChaseSpinner::new(CHASE_BASE_ANGLE);
        later_cycle.start(0.0, 300.0);
        later_cycle.request_stop(700.0);
        assert!(!later_cycle.advance(1_199.0));
        assert!(later_cycle.advance(1_200.0));
        assert!(!later_cycle.is_active());

        let mut immediate_stop = ChaseSpinner::new(CHASE_BASE_ANGLE);
        immediate_stop.start(1_000.0, 300.0);
        immediate_stop.request_stop(1_000.0);
        assert!(!immediate_stop.advance(1_599.0));
        assert!(immediate_stop.advance(1_600.0));
        assert!(!immediate_stop.is_active());
    }

    #[test]
    fn cancel_and_restart_clear_stopping_state() {
        let mut spinner = ChaseSpinner::new(CHASE_BASE_ANGLE);
        spinner.start(10.0, 300.0);
        spinner.request_stop(20.0);
        assert!(spinner.is_stopping());
        spinner.cancel();
        assert!(!spinner.is_active());
        assert!(spinner.sample(50.0).is_none());
        assert!(!spinner.advance(1_000.0));

        spinner.start(1_000.0, 300.0);
        spinner.request_stop(1_100.0);
        spinner.start(1_200.0, 300.0);
        assert!(!spinner.is_stopping());
        let frame = spinner.sample(1_200.0).unwrap();
        close(frame.value, 0.0);
    }

    #[test]
    fn frame_deadlines_follow_framerate_and_stop_deadline() {
        let mut spinner = ChaseSpinner::new(CHASE_BASE_ANGLE);
        assert_eq!(spinner.next_deadline_ms(0.0, 60.0), None);
        spinner.start(0.0, 300.0);
        let next = spinner.next_deadline_ms(0.0, 60.0).unwrap();
        close(next, 1000.0 / 60.0);
        let next = spinner.next_deadline_ms(next, 60.0).unwrap();
        close(next, 2.0 * 1000.0 / 60.0);
        spinner.request_stop(590.0);
        let end = spinner.next_deadline_ms(590.0, 60.0).unwrap();
        assert!(end <= 600.0 + 1e-9);
        assert_eq!(spinner.next_deadline_ms(600.0, 60.0), Some(600.0));
    }

    #[test]
    fn chase_ring_layer_places_one_ring_in_the_inner_offset() {
        let frame = ChaseSpinnerFrame {
            value: 75.0,
            base_angle: CHASE_BASE_ANGLE + 1.0,
            phase: ChasePhase::Emptying,
        };
        let colour = Paint::new(0.7, 0.4, 0.9, 1.0);
        let layer = chase_ring_layer(frame, colour, -4.0, 1.5);
        assert_eq!(layer.radius_offset, -4.0);
        assert_eq!(layer.thickness, Some(1.5));
        assert_eq!(layer.rings.len(), 1);
        assert_eq!(layer.rings[0].value, 75.0);
        assert_eq!(layer.rings[0].colour, colour);
        assert_eq!(layer.rings[0].radius_offset, 0.0);
        assert_eq!(layer.rings[0].thickness, None);
    }
}
