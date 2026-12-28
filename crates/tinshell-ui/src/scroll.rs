//! Scroll offset state, visible range and scrollbar thumb geometry.

use tinshell_draw::{Canvas, CornerRadii, Paint, Point, Rect};

use crate::style::UiStyle;

/// Surface logical pixels for one standard wheel notch (v120 / 8).
pub const WHEEL_NOTCH_PX: f64 = 15.0;

/// Device source for a scroll axis event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScrollSource {
    #[default]
    Unknown,
    Wheel,
    Finger,
    Continuous,
}

impl From<tinshell_window::AxisSource> for ScrollSource {
    fn from(source: tinshell_window::AxisSource) -> Self {
        match source {
            tinshell_window::AxisSource::Wheel => Self::Wheel,
            tinshell_window::AxisSource::Finger => Self::Finger,
            tinshell_window::AxisSource::Continuous => Self::Continuous,
            tinshell_window::AxisSource::Unknown => Self::Unknown,
        }
    }
}

impl ScrollSource {
    /// Finger and continuous sources carry touchpad-style pixel deltas that
    /// can build kinetic velocity. Wheel and unknown sources stay stepwise.
    pub fn is_touchpad(self) -> bool {
        matches!(self, Self::Finger | Self::Continuous)
    }
}

/// Kinetic velocity time constant in milliseconds. GTK kinetic scrolling uses
/// `DECELERATION_FRICTION` 4 per second (`dv/dt = -4 v`), so tau is 250 ms.
pub const FLICK_DECAY_TAU_MS: f64 = 250.0;
/// Velocity magnitude at which a coasting flick settles and stops.
pub const FLICK_STOP_VELOCITY: f64 = 0.02;
/// Minimum release velocity that starts a kinetic glide.
pub const FLICK_START_VELOCITY: f64 = 0.04;
/// Upper velocity cap in logical pixels per millisecond.
pub const FLICK_MAX_VELOCITY: f64 = 6.0;
/// Recent sample window used for the least-squares velocity fit, matching the
/// Android VelocityTracker horizon.
pub const FLICK_SAMPLE_HORIZON_MS: f64 = 100.0;
/// Pause before release that discards stale velocity, matching the Android
/// VelocityTracker stopped-pointer assumption.
pub const FLICK_RELEASE_STOPPED_MS: f64 = 40.0;
/// Silence after the last touchpad sample before release when no axis-stop
/// event arrives, matching the stopped-pointer assumption.
pub const FLICK_GESTURE_IDLE_MS: f64 = FLICK_RELEASE_STOPPED_MS;
/// Nominal frame interval used when a gesture has only one timed sample.
pub const FLICK_NOMINAL_FRAME_MS: f64 = 16.0;
/// Maximum retained samples in the velocity window.
pub const FLICK_MAX_SAMPLES: usize = 24;
/// Default frame cadence used when a caller passes no valid framerate.
pub const FLICK_DEFAULT_FRAMERATE: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct FlickSample {
    t: f64,
    x: f64,
    y: f64,
}

/// Touchpad velocity tracker and kinetic glide state for one scroll surface.
/// Wheel events cancel glide and stay stepwise. Touchpad samples fit velocity by
/// least squares; release glides with `dv/dt = -4 v` to the stop threshold.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlickScroll {
    samples: Vec<FlickSample>,
    velocity_x: f64,
    velocity_y: f64,
    sampling: bool,
    last_sample_ms: Option<f64>,
    last_input_ms: f64,
    coasting: bool,
    last_tick_ms: f64,
}

impl FlickScroll {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn velocity(&self) -> (f64, f64) {
        (self.velocity_x, self.velocity_y)
    }

    pub fn is_coasting(&self) -> bool {
        self.coasting
    }

    pub fn is_sampling(&self) -> bool {
        self.sampling
    }

    /// True while a gesture may produce motion or a glide is still active.
    pub fn is_active(&self) -> bool {
        self.coasting
            || (self.sampling && (self.velocity_x.hypot(self.velocity_y) >= FLICK_START_VELOCITY))
    }

    /// Drop all velocity sampling and glide state.
    pub fn cancel(&mut self) {
        self.samples.clear();
        self.velocity_x = 0.0;
        self.velocity_y = 0.0;
        self.sampling = false;
        self.last_sample_ms = None;
        self.last_input_ms = 0.0;
        self.coasting = false;
        self.last_tick_ms = 0.0;
    }

    /// Record one axis event. Non-touchpad sources cancel the glide and leave
    /// the raw delta as a discrete step. Touchpad deltas update fitted velocity;
    /// a stop event or idle deadline releases the glide without an extra step.
    pub fn input(&mut self, dx: f64, dy: f64, source: ScrollSource, stop: bool, timestamp_ms: u64) {
        let now = timestamp_ms as f64;
        if !source.is_touchpad() {
            self.cancel();
            return;
        }
        if stop {
            if !self.sampling && dx == 0.0 && dy == 0.0 {
                self.cancel();
                return;
            }
            if self.coasting {
                self.coasting = false;
                self.velocity_x = 0.0;
                self.velocity_y = 0.0;
            }
            if dx != 0.0 || dy != 0.0 {
                self.sample(dx, dy, now);
            }
            self.finish_gesture(now, true);
            return;
        }
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        if self.coasting {
            self.coasting = false;
            self.velocity_x = 0.0;
            self.velocity_y = 0.0;
            self.sampling = false;
            self.samples.clear();
        }
        self.sample(dx, dy, now);
    }

    fn sample(&mut self, dx: f64, dy: f64, now_ms: f64) {
        let continuing = self.sampling
            && self
                .last_sample_ms
                .is_some_and(|last| now_ms >= last && now_ms - last <= FLICK_SAMPLE_HORIZON_MS)
            && (now_ms - self.last_input_ms) <= FLICK_SAMPLE_HORIZON_MS;
        if !continuing {
            self.samples.clear();
        }
        match self.samples.last_mut() {
            Some(last) if now_ms <= last.t => {
                last.x += dx;
                last.y += dy;
            }
            _ => {
                let (px, py) = self
                    .samples
                    .last()
                    .map_or((0.0, 0.0), |last| (last.x, last.y));
                self.samples.push(FlickSample {
                    t: now_ms,
                    x: px + dx,
                    y: py + dy,
                });
            }
        }
        while self.samples.len() > FLICK_MAX_SAMPLES {
            self.samples.remove(0);
        }
        let newest = self.samples.last().map_or(now_ms, |last| last.t);
        while self.samples.len() > 2 && newest - self.samples[0].t > FLICK_SAMPLE_HORIZON_MS {
            self.samples.remove(0);
        }
        let (velocity_x, velocity_y) = self.fit_velocity();
        self.velocity_x = velocity_x;
        self.velocity_y = velocity_y;
        self.clamp_velocity();
        self.sampling = true;
        self.last_sample_ms = Some(now_ms);
        self.last_input_ms = now_ms;
    }

    fn fit_velocity(&self) -> (f64, f64) {
        match self.samples.as_slice() {
            [] => (0.0, 0.0),
            [only] => (
                only.x / FLICK_NOMINAL_FRAME_MS,
                only.y / FLICK_NOMINAL_FRAME_MS,
            ),
            samples => {
                let count = samples.len() as f64;
                let mean_t = samples.iter().map(|sample| sample.t).sum::<f64>() / count;
                let mean_x = samples.iter().map(|sample| sample.x).sum::<f64>() / count;
                let mean_y = samples.iter().map(|sample| sample.y).sum::<f64>() / count;
                let mut numerator_x = 0.0;
                let mut numerator_y = 0.0;
                let mut denominator = 0.0;
                for sample in samples {
                    let dt = sample.t - mean_t;
                    denominator += dt * dt;
                    numerator_x += dt * (sample.x - mean_x);
                    numerator_y += dt * (sample.y - mean_y);
                }
                if denominator <= f64::EPSILON {
                    (0.0, 0.0)
                } else {
                    (numerator_x / denominator, numerator_y / denominator)
                }
            }
        }
    }

    fn clamp_velocity(&mut self) {
        let speed = self.velocity_x.hypot(self.velocity_y);
        if speed > FLICK_MAX_VELOCITY {
            let scale = FLICK_MAX_VELOCITY / speed;
            self.velocity_x *= scale;
            self.velocity_y *= scale;
        }
    }

    fn finish_gesture(&mut self, now_ms: f64, require_fresh: bool) {
        self.sampling = false;
        self.last_sample_ms = None;
        let stale = require_fresh
            && self
                .samples
                .last()
                .is_none_or(|last| now_ms - last.t >= FLICK_RELEASE_STOPPED_MS);
        if stale {
            self.velocity_x = 0.0;
            self.velocity_y = 0.0;
        }
        self.samples.clear();
        let speed = self.velocity_x.hypot(self.velocity_y);
        if speed >= FLICK_START_VELOCITY {
            self.clamp_velocity();
            self.coasting = true;
            self.last_tick_ms = now_ms;
        } else {
            self.velocity_x = 0.0;
            self.velocity_y = 0.0;
            self.coasting = false;
        }
    }

    /// Next deadline for a pending gesture release or coasting frame.
    pub fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        let mut next: Option<f64> = None;
        let mut consider = |candidate: f64| {
            if candidate.is_finite() {
                next = Some(match next {
                    Some(current) => current.min(candidate),
                    None => candidate,
                });
            }
        };
        if self.sampling && self.velocity_x.hypot(self.velocity_y) >= FLICK_START_VELOCITY {
            consider(self.last_input_ms + FLICK_GESTURE_IDLE_MS);
        }
        if self.coasting {
            let interval = if framerate.is_finite() && framerate > 0.0 {
                1000.0 / framerate
            } else {
                1000.0 / FLICK_DEFAULT_FRAMERATE
            };
            let elapsed = (now_ms - self.last_tick_ms).max(0.0);
            let frames = (elapsed / interval).floor() + 1.0;
            consider(self.last_tick_ms + frames * interval);
        }
        next
    }

    /// Advance a coasting glide to `now_ms` and hand requested deltas to
    /// `apply`, which returns the deltas actually applied after clamping.
    /// A clipped axis stops so a fling never sticks at a boundary.
    pub fn advance(&mut self, now_ms: f64, mut apply: impl FnMut(f64, f64) -> (f64, f64)) -> bool {
        if self.sampling && now_ms >= self.last_input_ms + FLICK_GESTURE_IDLE_MS {
            let released = self.last_input_ms + FLICK_GESTURE_IDLE_MS;
            self.finish_gesture(released, false);
            self.last_tick_ms = released;
        }
        if !self.coasting {
            return false;
        }
        let dt = (now_ms - self.last_tick_ms).max(0.0);
        if dt <= 0.0 {
            return false;
        }
        let decay = (-dt / FLICK_DECAY_TAU_MS).exp();
        let dx = self.velocity_x * FLICK_DECAY_TAU_MS * (1.0 - decay);
        let dy = self.velocity_y * FLICK_DECAY_TAU_MS * (1.0 - decay);
        let (applied_x, applied_y) = apply(dx, dy);
        let stopped_x =
            dx != 0.0 && (applied_x.signum() != dx.signum() || applied_x.abs() + 1e-6 < dx.abs());
        let stopped_y =
            dy != 0.0 && (applied_y.signum() != dy.signum() || applied_y.abs() + 1e-6 < dy.abs());
        if stopped_x {
            self.velocity_x = 0.0;
        }
        if stopped_y {
            self.velocity_y = 0.0;
        }
        self.velocity_x *= decay;
        self.velocity_y *= decay;
        if self.velocity_x.hypot(self.velocity_y) < FLICK_STOP_VELOCITY {
            self.velocity_x = 0.0;
            self.velocity_y = 0.0;
            self.coasting = false;
        }
        self.last_tick_ms = now_ms;
        applied_x != 0.0 || applied_y != 0.0
    }

    /// Apply one coasting frame to a vertical [`ScrollState`].
    pub fn advance_scroll_state(&mut self, state: &mut ScrollState, now_ms: f64) -> bool {
        self.advance(now_ms, |_dx, dy| {
            let before = state.offset;
            state.scroll_by(dy);
            (0.0, state.offset - before)
        })
    }
}

/// Whole rows travelled by a raw surface wheel delta at `row_pitch` logical
/// pixels per row. Any nonzero delta moves at least one row so one mouse notch
/// advances a row list, while larger deltas scale with the logical delta.
pub fn wheel_rows(dy: f64, row_pitch: f64) -> i32 {
    if dy == 0.0 || !dy.is_finite() || row_pitch <= 0.0 || !row_pitch.is_finite() {
        return 0;
    }
    let rows = (dy.abs() / row_pitch).round().max(1.0) as i32;
    if dy > 0.0 { rows } else { -rows }
}

/// Scroll position for a clipped list.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrollState {
    pub offset: f64,
    pub content: f64,
    pub viewport: f64,
}

impl ScrollState {
    pub fn new(content: f64, viewport: f64) -> Self {
        Self {
            offset: 0.0,
            content: content.max(0.0),
            viewport: viewport.max(0.0),
        }
    }

    /// Largest useful offset.
    pub fn max_offset(&self) -> f64 {
        (self.content - self.viewport).max(0.0)
    }

    /// Move by `dy` and clamp to the content bounds. Returns true when the
    /// offset changed.
    pub fn scroll_by(&mut self, dy: f64) -> bool {
        let next = (self.offset + dy).clamp(0.0, self.max_offset());
        let changed = (next - self.offset).abs() > f64::EPSILON;
        self.offset = next;
        changed
    }

    /// Update content and viewport heights, keeping the offset in range.
    pub fn resize(&mut self, content: f64, viewport: f64) {
        self.content = content.max(0.0);
        self.viewport = viewport.max(0.0);
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    /// Jump to an offset, clamped to the content bounds.
    pub fn scroll_to(&mut self, offset: f64) -> bool {
        let next = offset.clamp(0.0, self.max_offset());
        let changed = (next - self.offset).abs() > f64::EPSILON;
        self.offset = next;
        changed
    }

    /// Scroll the least amount that makes row `index` visible.
    pub fn ensure_visible(&mut self, index: usize, row_height: f64) -> bool {
        if row_height <= 0.0 {
            return false;
        }
        let top = index as f64 * row_height;
        let bottom = top + row_height;
        if top < self.offset {
            self.scroll_to(top)
        } else if bottom > self.offset + self.viewport {
            self.scroll_to(bottom - self.viewport)
        } else {
            false
        }
    }

    /// Index range of rows visible at `row_height`.
    pub fn visible_range(&self, row_height: f64) -> (usize, usize) {
        if row_height <= 0.0 || self.viewport <= 0.0 {
            return (0, 0);
        }
        let start = (self.offset / row_height).floor().max(0.0) as usize;
        let end = ((self.offset + self.viewport) / row_height).ceil() as usize;
        (start, end)
    }

    /// Scrollbar thumb rectangle inside a vertical track.
    pub fn thumb_rect(&self, track: Rect) -> Option<Rect> {
        if self.content <= self.viewport || self.content <= 0.0 {
            return None;
        }
        let ratio = (self.viewport / self.content).clamp(0.0, 1.0);
        let height = (track.height * ratio).max(12.0).min(track.height);
        let max_offset = self.max_offset();
        let travel = (track.height - height).max(0.0);
        let y = if max_offset > 0.0 {
            track.y + travel * (self.offset / max_offset).clamp(0.0, 1.0)
        } else {
            track.y
        };
        Some(Rect::new(track.x, y, track.width, height))
    }
}

/// Paint a GTK overlay scrollbar thumb with its trough wash and overlap.
pub fn draw_overlay_scrollbar(canvas: &Canvas, thumb: Rect, horizontal: bool) {
    let radii = CornerRadii::uniform(1.0);
    canvas.fill_rounded_rect_masked(thumb, radii, Paint::new(1.0, 1.0, 1.0, 0.22));
    let (wash, overlap) = if horizontal {
        (
            Rect::new(
                thumb.x + 5.0,
                thumb.y - 3.0,
                (thumb.width - 10.0).max(0.0),
                8.0,
            ),
            Rect::new(
                thumb.x + 5.0,
                thumb.y,
                (thumb.width - 10.0).max(0.0),
                thumb.height,
            ),
        )
    } else {
        (
            Rect::new(
                thumb.x - 3.0,
                thumb.y + 5.0,
                8.0,
                (thumb.height - 10.0).max(0.0),
            ),
            Rect::new(
                thumb.x,
                thumb.y + 5.0,
                thumb.width,
                (thumb.height - 10.0).max(0.0),
            ),
        )
    };
    canvas.fill_rect(wash, Paint::new(0.0, 0.0, 0.0, 44.0 / 255.0));
    if overlap.width > 0.0 && overlap.height > 0.0 {
        let cr = canvas.context();
        let _ = cr.save();
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(74.0 / 255.0, 74.0 / 255.0, 75.0 / 255.0, 173.0 / 255.0);
        cr.rectangle(overlap.x, overlap.y, overlap.width, overlap.height);
        let _ = cr.fill();
        let _ = cr.restore();
    }
}

/// Paint a thin scrollbar thumb when the content overflows.
pub fn draw_scrollbar(canvas: &Canvas, style: &UiStyle, track: Rect, state: &ScrollState) {
    if let Some(thumb) = state.thumb_rect(track) {
        canvas.fill_rounded_rect(
            thumb,
            CornerRadii::uniform(thumb.width / 2.0),
            style.ink_faint,
        );
    }
}

mod scrollbar;
pub use scrollbar::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_visible_moves_the_minimum_offset() {
        let mut state = ScrollState::new(200.0, 50.0);
        assert!(!state.ensure_visible(1, 20.0));
        assert!(state.ensure_visible(5, 20.0));
        assert_eq!(state.offset, 70.0);
        assert!(state.ensure_visible(0, 20.0));
        assert_eq!(state.offset, 0.0);
        assert!(state.scroll_to(500.0));
        assert_eq!(state.offset, 150.0);
    }

    #[test]
    fn scroll_clamps_to_content_and_reports_visible_rows() {
        let mut state = ScrollState::new(100.0, 40.0);
        assert!(!state.scroll_by(-10.0));
        assert!(state.scroll_by(30.0));
        assert_eq!(state.offset, 30.0);
        assert!(state.scroll_by(500.0));
        assert_eq!(state.offset, 60.0);
        assert_eq!(state.visible_range(20.0), (3, 5));
        state.resize(30.0, 40.0);
        assert_eq!(state.offset, 0.0);
    }

    #[test]
    fn raw_wheel_delta_same_step_across_scroll_states_and_row_pitches() {
        let mut list = ScrollState::new(400.0, 100.0);
        let mut details = ScrollState::new(400.0, 120.0);
        assert!(list.scroll_by(15.0));
        assert!(details.scroll_by(15.0));
        assert_eq!(list.offset, 15.0);
        assert_eq!(details.offset, 15.0);
        assert_eq!(wheel_rows(15.0, 44.0), 1);
        assert_eq!(wheel_rows(15.0, 46.0), 1);
        assert_eq!(wheel_rows(15.0, 26.0), 1);
        assert_eq!(wheel_rows(-15.0, 44.0), -1);
        assert_eq!(wheel_rows(90.0, 44.0), 2);
        assert_eq!(wheel_rows(0.0, 44.0), 0);
    }

    fn viewport() -> Rect {
        Rect::new(0.0, 0.0, 200.0, 200.0)
    }

    fn overflow_state() -> ScrollState {
        ScrollState::new(400.0, 100.0)
    }

    fn pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride() as usize;
        let mut out = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = y as usize * stride + x as usize * 4;
                out = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        out
    }

    #[test]
    fn shared_scrollbar_metrics_and_shape_scale_with_spec() {
        let notes = ScrollbarSpec::notes();
        assert_eq!(ScrollbarSpec::default(), notes);
        assert_eq!(notes.metrics(0.0).width, 2.0);
        assert_eq!(notes.metrics(1.0).width, 2.0);
        assert_eq!(notes.metrics(0.0).alpha, 0.22);
        assert_eq!(notes.metrics(0.0).radius, 1.0);
        assert_eq!(notes.visibility, ScrollbarVisibility::Auto);
        assert!(notes.retractible);
        assert!(!notes.interactive);

        let dock = ScrollbarSpec::dock_menu();
        assert_eq!(
            dock.metrics(0.0),
            ScrollbarMetrics {
                width: 2.0,
                alpha: 0.22,
                radius: 1.0
            }
        );
        assert_eq!(dock.metrics(1.0), dock.metrics(0.0));
        assert_eq!(dock.proximity_px, 24.0);
        let layout = Scrollbar::new(dock)
            .layout(viewport(), &overflow_state())
            .unwrap();
        assert_eq!(layout.thumb.width, 2.0);
        assert_eq!(layout.thumb.x, 200.0 - 8.0 - 2.0);
        assert_eq!(layout.track.width, 2.0);
        assert_eq!(layout.track.right(), 200.0 - 8.0);

        let custom = ScrollbarSpec {
            thin_width: 4.0,
            rest_radius: 2.0,
            thin_alpha: 0.1,
            transition_ms: 0.0,
            ..dock
        };
        let thin = Scrollbar::new(custom)
            .layout(viewport(), &overflow_state())
            .unwrap();
        assert_eq!(thin.width, 4.0);
        assert_eq!(thin.radius, 2.0);
        assert!((thin.alpha - 0.1).abs() < 1e-9);
        let mut hovered = Scrollbar::new(custom);
        hovered.set_pointer(true, false, 0.0);
        assert_eq!(hovered.factor(), 1.0);
        let layout = hovered.layout(viewport(), &overflow_state()).unwrap();
        assert_eq!(layout.width, 4.0);
        assert_eq!(layout.radius, 2.0);
        assert!((layout.alpha - 0.1).abs() < 1e-9);
        assert_eq!(layout.thumb.width, 4.0);
    }

    #[test]
    fn notes_spec_is_auto_retractible_with_fade_deadlines() {
        let spec = ScrollbarSpec::notes();
        let mut sb = Scrollbar::new(spec);
        assert!(!sb.is_visible(viewport(), &overflow_state()));
        assert_eq!(sb.opacity(), 0.0);
        assert_eq!(sb.next_deadline_ms(100.0, 60.0), None);

        sb.note_activity(100.0);
        let layout = sb.layout(viewport(), &overflow_state()).unwrap();
        assert_eq!(layout.opacity, 1.0);
        assert_eq!(layout.thumb, Rect::new(190.0, 8.0, 2.0, 46.0));
        assert!((layout.alpha - 0.22).abs() < 1e-9);
        assert_eq!(sb.next_deadline_ms(100.0, 60.0), Some(1100.0));

        sb.tick(1099.0);
        assert!(sb.is_visible(viewport(), &overflow_state()));
        sb.tick(1100.0);
        assert!(sb.opacity() > 0.99);
        let frame = sb.next_deadline_ms(1100.0, 60.0).unwrap();
        assert!(frame > 1100.0 && frame <= 1260.0);
        sb.tick(1180.0);
        let mid = sb.opacity();
        assert!(mid > 0.0 && mid < 1.0);
        assert!(sb.is_visible(viewport(), &overflow_state()));
        let frame = sb.next_deadline_ms(1180.0, 60.0).unwrap();
        assert!(frame > 1180.0 && frame <= 1260.0);
        sb.tick(1260.0);
        assert_eq!(sb.opacity(), 0.0);
        assert!(!sb.is_visible(viewport(), &overflow_state()));
        assert_eq!(sb.next_deadline_ms(1260.0, 60.0), None);

        let mut hovered = Scrollbar::new(spec);
        hovered.set_pointer(true, true, 0.0);
        assert!(hovered.is_visible(viewport(), &overflow_state()));
        assert_eq!(hovered.next_deadline_ms(500.0, 60.0), None);
        hovered.tick(5000.0);
        assert!(hovered.is_visible(viewport(), &overflow_state()));
        hovered.set_pointer(false, false, 5000.0);
        let first = hovered.next_deadline_ms(5000.0, 60.0).unwrap();
        assert!(first <= 6000.0);
        let mut now = 5000.0;
        for _ in 0..1000 {
            let Some(deadline) = hovered.next_deadline_ms(now, 60.0) else {
                break;
            };
            now = deadline.max(now);
            hovered.tick(now);
        }
        assert!(now >= 6000.0);
        assert!(!hovered.is_visible(viewport(), &overflow_state()));
    }

    #[test]
    fn visibility_policies_hide_overflow_only_and_auto_without_overflow() {
        let fitting = ScrollState::new(50.0, 100.0);
        let always = ScrollbarSpec {
            visibility: ScrollbarVisibility::AlwaysVisible,
            ..ScrollbarSpec::notes()
        };
        let sb = Scrollbar::new(always);
        let layout = sb.layout(viewport(), &fitting).unwrap();
        assert_eq!(layout.thumb.height, 184.0);
        assert!(
            sb.hit_test(viewport(), &fitting, Point::new(191.0, 50.0))
                .is_none()
        );

        let mut overflow = Scrollbar::new(ScrollbarSpec::dock_menu());
        assert!(!overflow.is_visible(viewport(), &fitting));
        assert!(overflow.is_visible(viewport(), &overflow_state()));
        overflow.note_activity(0.0);

        let no_retract = ScrollbarSpec {
            retractible: false,
            ..ScrollbarSpec::notes()
        };
        let mut auto = Scrollbar::new(no_retract);
        assert!(!auto.is_visible(viewport(), &fitting));
        auto.note_activity(0.0);
        auto.set_pointer(true, true, 0.0);
        assert!(!auto.is_visible(viewport(), &fitting));
        let overflow = auto.layout(viewport(), &overflow_state()).unwrap();
        assert_eq!(overflow.opacity, 1.0);
        auto.tick(10_000.0);
        assert!(auto.is_visible(viewport(), &overflow_state()));
        assert_eq!(auto.next_deadline_ms(10_000.0, 60.0), None);

        let mut retractible = Scrollbar::new(ScrollbarSpec::notes());
        retractible.note_activity(0.0);
        retractible.set_pointer(true, true, 0.0);
        assert!(!retractible.is_visible(viewport(), &fitting));
        assert!(retractible.is_visible(viewport(), &overflow_state()));
    }

    #[test]
    fn interactive_hit_drag_click_and_visual_isolation() {
        let spec = ScrollbarSpec {
            interactive: true,
            transition_ms: 0.0,
            ..ScrollbarSpec::dock_menu()
        };
        let visual = Scrollbar::new(ScrollbarSpec::dock_menu());
        let interactive = Scrollbar::new(spec);
        let state = overflow_state();
        let layout = interactive.layout(viewport(), &state).unwrap();
        let thumb_center = Point::new(
            layout.thumb.x + layout.thumb.width / 2.0,
            layout.thumb.y + layout.thumb.height / 2.0,
        );
        let track_point = Point::new(layout.track.x + 1.0, 120.0);
        let outside = Point::new(40.0, 120.0);
        assert_eq!(visual.hit_test(viewport(), &state, thumb_center), None);
        assert_eq!(visual.hit_test(viewport(), &state, track_point), None);
        assert_eq!(
            visual.drag_offset(viewport(), &state, thumb_center, 5.0),
            None
        );
        assert_eq!(
            visual.track_click_offset(viewport(), &state, track_point),
            None
        );
        assert_eq!(
            interactive.hit_test(viewport(), &state, thumb_center),
            Some(ScrollbarHit::Thumb)
        );
        assert_eq!(
            interactive.hit_test(viewport(), &state, track_point),
            Some(ScrollbarHit::Track)
        );
        assert_eq!(interactive.hit_test(viewport(), &state, outside), None);

        let travel = 184.0 - 46.0;
        let dragged = interactive
            .drag_offset(viewport(), &state, Point::new(190.0, 100.0), 10.0)
            .unwrap();
        assert!((dragged - (90.0 - 8.0) / travel * 300.0).abs() < 1e-6);
        let bottom = interactive
            .drag_offset(viewport(), &state, Point::new(190.0, 500.0), 10.0)
            .unwrap();
        assert!((bottom - 300.0).abs() < 1e-6);
        let clicked = interactive
            .track_click_offset(viewport(), &state, Point::new(190.0, 100.0))
            .unwrap();
        assert!((clicked - (100.0 - 23.0 - 8.0) / travel * 300.0).abs() < 1e-6);

        let hidden = ScrollbarSpec {
            interactive: true,
            visibility: ScrollbarVisibility::Auto,
            transition_ms: 0.0,
            ..ScrollbarSpec::notes()
        };
        let mut auto = Scrollbar::new(hidden);
        assert_eq!(auto.hit_test(viewport(), &state, thumb_center), None);
        auto.note_activity(0.0);
        assert_eq!(
            auto.hit_test(viewport(), &state, thumb_center),
            Some(ScrollbarHit::Thumb)
        );
        auto.tick(1000.0);
        assert_eq!(auto.hit_test(viewport(), &state, thumb_center), None);
    }

    #[test]
    fn thumb_is_proportional_with_custom_minimum_and_horizontal_orientation() {
        let mut spec = ScrollbarSpec::dock_menu();
        spec.min_thumb_length = 80.0;
        let sb = Scrollbar::new(spec);
        let track_start = 8.0;
        let track_len = 184.0;
        let state = ScrollState::new(400.0, 100.0);
        let layout = sb.layout(viewport(), &state).unwrap();
        assert_eq!(layout.thumb.height, 80.0);
        assert_eq!(layout.thumb.y, track_start);
        let mut scrolled = state;
        scrolled.offset = scrolled.max_offset();
        let layout = sb.layout(viewport(), &scrolled).unwrap();
        assert!((layout.thumb.bottom() - (track_start + track_len)).abs() < 1e-9);

        let horizontal = ScrollbarSpec {
            orientation: ScrollbarOrientation::Horizontal,
            visibility: ScrollbarVisibility::OverflowOnly,
            ..ScrollbarSpec::dock_menu()
        };
        let sb = Scrollbar::new(horizontal);
        let view = Rect::new(10.0, 20.0, 200.0, 100.0);
        let state = ScrollState::new(400.0, 100.0);
        let layout = sb.layout(view, &state).unwrap();
        assert_eq!(layout.thumb, Rect::new(18.0, 110.0, 46.0, 2.0));
        assert_eq!(layout.track.x, 18.0);
        assert_eq!(layout.track.width, 184.0);
        assert_eq!(layout.track.bottom(), 112.0);
        let mut scrolled = state;
        scrolled.offset = scrolled.max_offset();
        let layout = sb.layout(view, &scrolled).unwrap();
        assert_eq!(layout.thumb.x, 156.0);
        assert_eq!(layout.thumb.right(), 202.0);
    }

    #[test]
    fn neutral_thin_strip_paint_has_no_wider_rectangle() {
        let sb = Scrollbar::new(ScrollbarSpec::dock_menu());
        let layout = sb.layout(viewport(), &overflow_state()).unwrap();
        assert_eq!(layout.colour.r, layout.colour.g);
        assert_eq!(layout.colour.g, layout.colour.b);
        assert!((layout.alpha - 0.22).abs() < 1e-9);
        assert!((layout.colour.a - 0.22).abs() < 1e-9);

        let mut fading = Scrollbar::new(ScrollbarSpec::notes());
        fading.note_activity(0.0);
        fading.tick(1000.0);
        fading.tick(1080.0);
        let layout = fading.layout(viewport(), &overflow_state()).unwrap();
        assert!(layout.opacity > 0.0 && layout.opacity < 1.0);
        assert!((layout.alpha - 0.22 * layout.opacity).abs() < 1e-9);
        assert!((layout.colour.a - layout.alpha).abs() < 1e-9);

        for mut spec in [ScrollbarSpec::dock_menu(), ScrollbarSpec::notes()] {
            spec.transition_ms = 0.0;
            let mut sb = Scrollbar::new(spec);
            sb.set_pointer(true, true, 0.0);
            sb.note_activity(0.0);
            sb.tick(0.0);
            let (surface, cr) = Canvas::new_surface(200, 200).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            let layout = sb.paint(&canvas, viewport(), &overflow_state()).unwrap();
            drop(cr);
            surface.flush();
            let thumb_pixel = pixel(
                &surface,
                (layout.thumb.x + layout.thumb.width / 2.0) as i32,
                (layout.thumb.y + layout.thumb.height / 2.0) as i32,
            );
            assert!(thumb_pixel.3 > 0);
            assert_eq!(thumb_pixel.0, thumb_pixel.1);
            assert_eq!(thumb_pixel.1, thumb_pixel.2);
            let left = pixel(
                &surface,
                (layout.thumb.x - 2.0) as i32,
                (layout.thumb.y + layout.thumb.height / 2.0) as i32,
            );
            let right = pixel(
                &surface,
                (layout.thumb.right() + 1.0) as i32,
                (layout.thumb.y + layout.thumb.height / 2.0) as i32,
            );
            assert_eq!(left.3, 0, "no wider rectangle or wash left of strip");
            assert_eq!(right.3, 0, "no wider rectangle or track right of strip");
        }
    }

    #[test]
    fn flick_velocity_samples_decays_and_settles() {
        let mut flick = FlickScroll::new();
        flick.input(0.0, 16.0, ScrollSource::Finger, false, 100);
        flick.input(0.0, 16.0, ScrollSource::Finger, false, 116);
        let (vx, vy) = flick.velocity();
        assert_eq!(vx, 0.0);
        assert!(vy > 0.5 && vy <= 1.2, "vy {vy}");
        assert!(!flick.is_coasting());
        assert_eq!(flick.next_deadline_ms(120.0, 60.0), Some(156.0));
        flick.input(0.0, 0.0, ScrollSource::Finger, true, 124);
        assert!(flick.is_coasting());
        let first = flick.next_deadline_ms(124.0, 60.0).unwrap();
        assert!(first > 124.0 && first <= 142.0);
        let mut now = 124.0;
        let mut total = 0.0;
        let mut frames = 0;
        while flick.is_coasting() && frames < 500 {
            now = flick.next_deadline_ms(now, 60.0).unwrap_or(now + 16.0);
            let moved = flick.advance(now, |_dx, dy| {
                total += dy;
                (0.0, dy)
            });
            if moved {
                frames += 1;
            }
        }
        assert!(!flick.is_coasting());
        assert!(frames > 2 && frames < 200, "frames {frames}");
        assert!(total > 20.0 && total < 1000.0, "total {total}");
        assert_eq!(flick.next_deadline_ms(now, 60.0), None);
    }

    #[test]
    fn flick_wheel_stays_stepwise_and_cancels_touchpad_glide() {
        let mut flick = FlickScroll::new();
        flick.input(0.0, 20.0, ScrollSource::Wheel, false, 100);
        assert!(!flick.is_active());
        assert_eq!(flick.velocity(), (0.0, 0.0));
        assert_eq!(flick.next_deadline_ms(100.0, 60.0), None);

        flick.input(0.0, 16.0, ScrollSource::Finger, false, 200);
        flick.input(0.0, 0.0, ScrollSource::Finger, true, 216);
        assert!(flick.is_coasting());
        flick.input(0.0, 15.0, ScrollSource::Wheel, false, 220);
        assert!(!flick.is_active());
        assert_eq!(flick.next_deadline_ms(220.0, 60.0), None);

        flick.input(0.0, 16.0, ScrollSource::Continuous, false, 300);
        flick.input(0.0, 0.0, ScrollSource::Continuous, true, 316);
        assert!(flick.is_coasting());
        flick.input(0.0, 8.0, ScrollSource::Finger, false, 324);
        assert!(!flick.is_coasting());
        assert!(flick.is_sampling());
    }

    #[test]
    fn flick_clamps_stops_axis_and_cancel_clears_state() {
        let mut flick = FlickScroll::new();
        flick.input(0.0, 16.0, ScrollSource::Finger, false, 0);
        flick.input(0.0, 0.0, ScrollSource::Finger, true, 16);
        assert!(flick.is_coasting());
        let moved = flick.advance(32.0, |_dx, _dy| (0.0, 0.0));
        assert!(!moved);
        assert!(!flick.is_coasting(), "clipped axis stops the glide");

        flick.input(0.0, 16.0, ScrollSource::Finger, false, 100);
        flick.input(0.0, 0.0, ScrollSource::Finger, true, 116);
        assert!(flick.is_coasting());
        flick.cancel();
        assert!(!flick.is_active());
        assert_eq!(flick.velocity(), (0.0, 0.0));
        assert_eq!(flick.next_deadline_ms(132.0, 60.0), None);
    }

    #[test]
    fn flick_idle_release_and_scroll_state_advance_clamp() {
        let mut flick = FlickScroll::new();
        flick.input(0.0, 16.0, ScrollSource::Finger, false, 0);
        assert!(flick.is_sampling());
        assert_eq!(flick.next_deadline_ms(10.0, 60.0), Some(40.0));
        let mut state = ScrollState::new(100.0, 50.0);
        let before = state.offset;
        assert!(!flick.advance_scroll_state(&mut state, 40.0));
        assert!(flick.is_coasting(), "idle deadline releases the gesture");
        let mut now = 40.0;
        while flick.is_coasting() && now < 4000.0 {
            now = flick.next_deadline_ms(now, 60.0).unwrap_or(now + 16.0);
            flick.advance_scroll_state(&mut state, now);
        }
        assert!(state.offset > before);
        assert!(state.offset <= state.max_offset());
    }

    fn apply_direct(offset: &mut f64, dy: f64) -> f64 {
        *offset += dy;
        dy
    }

    /// Feed a 60 Hz touchpad drag through the engine while the caller applies
    /// each raw delta directly.
    fn drag_gesture(flick: &mut FlickScroll, frame_dy: f64, frames: usize) -> (f64, Vec<f64>, u64) {
        let mut offset = 0.0;
        let mut direct = Vec::with_capacity(frames);
        let mut timestamp = 1_000u64;
        for _ in 0..frames {
            flick.input(0.0, frame_dy, ScrollSource::Finger, false, timestamp);
            assert!(!flick.is_coasting(), "drag must not coast before release");
            direct.push(apply_direct(&mut offset, frame_dy));
            timestamp += 16;
        }
        let release = timestamp + 8;
        flick.input(0.0, 0.0, ScrollSource::Finger, true, release);
        (offset, direct, release)
    }

    fn coast_frames(
        flick: &mut FlickScroll,
        offset: &mut f64,
        release_ms: u64,
        limit: usize,
    ) -> Vec<f64> {
        let mut now = release_ms as f64;
        let mut steps = Vec::new();
        while flick.is_coasting() && steps.len() < limit {
            now = flick.next_deadline_ms(now, 60.0).unwrap_or(now + 16.0);
            let before = *offset;
            flick.advance(now, |_dx, dy| {
                let applied = apply_direct(offset, dy);
                (0.0, applied)
            });
            steps.push(*offset - before);
        }
        steps
    }

    #[test]
    fn flick_drag_follows_raw_deltas_and_release_continuity_decays_monotonically() {
        let mut flick = FlickScroll::new();
        let (mut offset, direct, release) = drag_gesture(&mut flick, 8.0, 12);
        assert_eq!(direct, vec![8.0; 12]);
        assert!((offset - 96.0).abs() < 1e-9);
        let (vx, vy) = flick.velocity();
        assert_eq!(vx, 0.0);
        assert!((vy - 0.5).abs() < 0.08, "release velocity {vy}");
        assert!(!flick.advance(release as f64, |_dx, dy| (0.0, dy)));
        let steps = coast_frames(&mut flick, &mut offset, release, 400);
        assert!(steps.len() > 10, "coast settled too fast: {steps:?}");
        let last_finger_velocity = *direct.last().unwrap() / 16.0;
        let per_frame = last_finger_velocity * (1000.0 / FLICK_DEFAULT_FRAMERATE);
        assert!(
            steps[0] > 0.0 && steps[0] <= per_frame + 1e-6,
            "first post-lift step {} exceeds finger velocity {per_frame} per frame",
            steps[0]
        );
        for pair in steps.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-9,
                "coast accelerated after lift: {pair:?}"
            );
        }
        assert!(steps.last().copied().unwrap_or(0.0) > 0.0);
        assert!(!flick.is_coasting());
        assert!(!flick.is_active());
        let travel = offset - 96.0;
        assert!(travel > 50.0 && travel < 300.0, "coast travel {travel}");
    }

    #[test]
    fn flick_fast_fling_travels_farther_and_longer_than_slow_drag() {
        let mut fast = FlickScroll::new();
        let (mut fast_offset, _, fast_release) = drag_gesture(&mut fast, 12.0, 10);
        let fast_steps = coast_frames(&mut fast, &mut fast_offset, fast_release, 400);
        let mut slow = FlickScroll::new();
        let (mut slow_offset, _, slow_release) = drag_gesture(&mut slow, 1.5, 10);
        let slow_steps = coast_frames(&mut slow, &mut slow_offset, slow_release, 400);
        let fast_travel = fast_offset - 120.0;
        let slow_travel = slow_offset - 15.0;
        assert!(
            fast_travel > slow_travel * 3.0,
            "fast {fast_travel} slow {slow_travel}"
        );
        assert!(
            fast_steps.len() > slow_steps.len() + 5,
            "fast frames {} slow frames {}",
            fast_steps.len(),
            slow_steps.len()
        );

        let mut crawl = FlickScroll::new();
        let (mut crawl_offset, _, crawl_release) = drag_gesture(&mut crawl, 0.4, 8);
        let crawl_steps = coast_frames(&mut crawl, &mut crawl_offset, crawl_release, 100);
        assert!(crawl_steps.is_empty(), "slow drag coasted: {crawl_steps:?}");
        assert!((crawl_offset - 3.2).abs() < 1e-9);
    }

    #[test]
    fn flick_new_touch_reversal_cancels_glide_and_stale_release_does_not_fling() {
        let mut flick = FlickScroll::new();
        let (mut offset, _, release) = drag_gesture(&mut flick, 8.0, 8);
        assert!(flick.is_coasting());
        let now = release as f64;
        flick.advance(now + 16.0, |_dx, dy| {
            offset += dy;
            (0.0, dy)
        });
        let before = offset;
        flick.input(0.0, -6.0, ScrollSource::Finger, false, release + 24);
        assert!(!flick.is_coasting(), "new touch cancels the prior glide");
        assert!(flick.is_sampling());
        offset += -6.0;
        assert!(flick.velocity().1 < 0.0, "reversal flips velocity");
        assert!(!flick.advance(now + 40.0, |_dx, dy| (0.0, dy)));
        assert!((offset - (before - 6.0)).abs() < 1e-9);

        let mut held = FlickScroll::new();
        held.input(0.0, 8.0, ScrollSource::Finger, false, 100);
        held.input(0.0, 8.0, ScrollSource::Finger, false, 116);
        assert!(held.velocity().1 >= FLICK_START_VELOCITY);
        held.input(0.0, 0.0, ScrollSource::Finger, true, 156);
        assert!(
            !held.is_coasting() && !held.is_active(),
            "holding still before lift must not fling"
        );
        assert_eq!(held.velocity(), (0.0, 0.0));
    }

    #[test]
    fn flick_batched_same_timestamp_samples_do_not_inflate_release_velocity() {
        let mut flick = FlickScroll::new();
        for _ in 0..4 {
            flick.input(0.0, 4.0, ScrollSource::Finger, false, 100);
        }
        let (_, vy) = flick.velocity();
        assert!(vy <= 1.1, "batched frame inflated velocity to {vy}");
        flick.input(0.0, 0.0, ScrollSource::Finger, true, 116);
        assert!(flick.is_coasting());
        let mut offset = 16.0;
        let steps = coast_frames(&mut flick, &mut offset, 116, 400);
        assert!(
            steps[0] <= 20.0,
            "batched release jumped by {} px on first frame",
            steps[0]
        );
        let travel = offset - 16.0;
        assert!(travel < 400.0, "batched travel {travel}");
    }

    #[test]
    fn flick_stop_with_final_delta_keeps_position_continuity() {
        let mut flick = FlickScroll::new();
        flick.input(0.0, 8.0, ScrollSource::Finger, false, 0);
        flick.input(0.0, 8.0, ScrollSource::Finger, false, 16);
        flick.input(0.0, 8.0, ScrollSource::Finger, true, 32);
        assert!(flick.is_coasting());
        assert!(!flick.advance(32.0, |_dx, dy| (0.0, dy)));
        let mut offset = 24.0;
        let steps = coast_frames(&mut flick, &mut offset, 32, 400);
        let per_frame = 0.5 * (1000.0 / FLICK_DEFAULT_FRAMERATE);
        assert!(
            steps[0] > 0.0 && steps[0] <= per_frame + 1e-6,
            "first coast step {} exceeds finger velocity per frame {per_frame}",
            steps[0]
        );
        assert!(steps.windows(2).all(|pair| pair[1] <= pair[0] + 1e-9));
    }

    #[test]
    fn thumb_geometry_tracks_offset_and_hides_when_content_fits() {
        let track = Rect::new(98.0, 0.0, 2.0, 100.0);
        let mut state = ScrollState::new(200.0, 50.0);
        let top = state.thumb_rect(track).unwrap();
        assert_eq!(top.y, 0.0);
        assert_eq!(top.height, 25.0);
        state.offset = 150.0;
        let bottom = state.thumb_rect(track).unwrap();
        assert_eq!(bottom.y, 75.0);
        let fitting = ScrollState::new(20.0, 50.0);
        assert_eq!(fitting.thumb_rect(track), None);
    }
}
