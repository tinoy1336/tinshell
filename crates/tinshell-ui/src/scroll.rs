//! Scroll offset state, visible range and scrollbar thumb geometry.

use tinshell_draw::{Canvas, CornerRadii, Paint, Point, Rect};

use crate::style::UiStyle;

/// Surface logical pixels for one standard wheel notch (v120 / 8).
pub const WHEEL_NOTCH_PX: f64 = 15.0;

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

/// Former dock menu scrollbar defaults and the notes overlay hover strip.
pub const SCROLLBAR_NEAR_PX: f64 = 24.0;
pub const SCROLLBAR_THIN_WIDTH: f64 = 2.0;
pub const SCROLLBAR_WIDE_WIDTH: f64 = 7.0;
pub const SCROLLBAR_THIN_ALPHA: f64 = 0.22;
pub const SCROLLBAR_WIDE_ALPHA: f64 = 0.3;
pub const SCROLLBAR_TRANSITION_MS: f64 = 160.0;
pub const SCROLLBAR_RIGHT_INSET: f64 = 8.0;
pub const SCROLLBAR_MIN_THUMB: f64 = 12.0;
pub const SCROLLBAR_HIDE_DELAY_MS: f64 = 1000.0;
pub const SCROLLBAR_NOTES_HOVER_PX: f64 = 10.0;

/// Scroll axis for the shared scrollbar component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarOrientation {
    Vertical,
    Horizontal,
}

impl ScrollbarOrientation {
    fn axis_start(self, rect: Rect) -> f64 {
        match self {
            Self::Vertical => rect.y,
            Self::Horizontal => rect.x,
        }
    }

    fn axis_len(self, rect: Rect) -> f64 {
        match self {
            Self::Vertical => rect.height,
            Self::Horizontal => rect.width,
        }
    }

    fn cross_end(self, rect: Rect) -> f64 {
        match self {
            Self::Vertical => rect.right(),
            Self::Horizontal => rect.bottom(),
        }
    }

    fn point_axis(self, point: Point) -> f64 {
        match self {
            Self::Vertical => point.y,
            Self::Horizontal => point.x,
        }
    }

    fn rect(self, axis_start: f64, axis_len: f64, cross_start: f64, cross_len: f64) -> Rect {
        match self {
            Self::Vertical => Rect::new(cross_start, axis_start, cross_len, axis_len.max(0.0)),
            Self::Horizontal => Rect::new(axis_start, cross_start, axis_len.max(0.0), cross_len),
        }
    }
}

/// When the shared scrollbar is allowed to be visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarVisibility {
    /// Visible whenever a viewport exists, including a full thumb when fitting.
    AlwaysVisible,
    /// Visible only while the content overflows the viewport.
    OverflowOnly,
    /// Overflow-only with pointer/scroll activity and optional idle retraction.
    Auto,
}

/// Optional pill track painted behind the thumb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarTrack {
    pub width: f64,
    pub colour: Paint,
}

/// One resolved shape for a scrollbar at a given proximity factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarMetrics {
    pub width: f64,
    pub alpha: f64,
    pub radius: f64,
}

/// Site configuration for the shared rounded-pill scrollbar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarSpec {
    pub orientation: ScrollbarOrientation,
    pub visibility: ScrollbarVisibility,
    pub retractible: bool,
    pub interactive: bool,
    pub thin_width: f64,
    pub wide_width: f64,
    pub rest_radius: f64,
    pub wide_radius: f64,
    pub inset: f64,
    pub margin: f64,
    pub min_thumb_length: f64,
    pub colour: Paint,
    pub thin_alpha: f64,
    pub wide_alpha: f64,
    pub track: Option<ScrollbarTrack>,
    pub transition_ms: f64,
    pub proximity_px: f64,
    pub retract_delay_ms: f64,
    pub overlay_cue: bool,
}

impl Default for ScrollbarSpec {
    fn default() -> Self {
        Self::notes()
    }
}

impl ScrollbarSpec {
    /// Notes overlay scrollbar: thin neutral pill, overlay cue, hover/scroll
    /// visibility with a one second idle window. Pass the whole card rect as
    /// the viewport so the 8 px inset and margin reproduce notes' track.
    pub fn notes() -> Self {
        Self {
            orientation: ScrollbarOrientation::Vertical,
            visibility: ScrollbarVisibility::Auto,
            retractible: true,
            interactive: false,
            thin_width: SCROLLBAR_THIN_WIDTH,
            wide_width: SCROLLBAR_THIN_WIDTH,
            rest_radius: 1.0,
            wide_radius: 1.0,
            inset: SCROLLBAR_RIGHT_INSET,
            margin: SCROLLBAR_RIGHT_INSET,
            min_thumb_length: SCROLLBAR_MIN_THUMB,
            colour: Paint::new(1.0, 1.0, 1.0, 1.0),
            thin_alpha: SCROLLBAR_THIN_ALPHA,
            wide_alpha: SCROLLBAR_THIN_ALPHA,
            track: None,
            transition_ms: SCROLLBAR_TRANSITION_MS,
            proximity_px: SCROLLBAR_NOTES_HOVER_PX,
            retract_delay_ms: SCROLLBAR_HIDE_DELAY_MS,
            overlay_cue: true,
        }
    }

    /// Former dock menu scrollbar: always visible on overflow, proximity/wide
    /// expansion over 160 ms, 24 px hover zone and plain neutral thumb.
    pub fn dock_menu() -> Self {
        Self {
            orientation: ScrollbarOrientation::Vertical,
            visibility: ScrollbarVisibility::OverflowOnly,
            retractible: false,
            interactive: false,
            thin_width: SCROLLBAR_THIN_WIDTH,
            wide_width: SCROLLBAR_WIDE_WIDTH,
            rest_radius: 1.0,
            wide_radius: 3.0,
            inset: SCROLLBAR_RIGHT_INSET,
            margin: SCROLLBAR_RIGHT_INSET,
            min_thumb_length: SCROLLBAR_MIN_THUMB,
            colour: Paint::new(1.0, 1.0, 1.0, 1.0),
            thin_alpha: SCROLLBAR_THIN_ALPHA,
            wide_alpha: SCROLLBAR_WIDE_ALPHA,
            track: None,
            transition_ms: SCROLLBAR_TRANSITION_MS,
            proximity_px: SCROLLBAR_NEAR_PX,
            retract_delay_ms: 0.0,
            overlay_cue: false,
        }
    }

    /// Interpolate width, opacity and radius over the proximity factor.
    pub fn metrics(&self, factor: f64) -> ScrollbarMetrics {
        let factor = factor.clamp(0.0, 1.0);
        ScrollbarMetrics {
            width: self.thin_width + (self.wide_width - self.thin_width) * factor,
            alpha: self.thin_alpha + (self.wide_alpha - self.thin_alpha) * factor,
            radius: self.rest_radius + (self.wide_radius - self.rest_radius) * factor,
        }
    }
}

/// Which part of an interactive scrollbar a pointer hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarHit {
    Thumb,
    Track,
}

/// Painted geometry and resolved colours for one scrollbar frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarLayout {
    /// Rail rectangle used for track hits and pointer math.
    pub track: Rect,
    pub thumb: Rect,
    pub width: f64,
    pub radius: f64,
    /// Effective thumb alpha after factor, colour alpha and visibility fade.
    pub alpha: f64,
    pub opacity: f64,
    pub colour: Paint,
}

fn css_ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let x = |u: f64| {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * 0.25 + 3.0 * inv * u * u * 0.25 + u * u * u
    };
    let y = |u: f64| {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * 0.1 + 3.0 * inv * u * u + u * u * u
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..30 {
        let mid = (low + high) / 2.0;
        if x(mid) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    y((low + high) / 2.0)
}

fn frame_deadline_ms(start_ms: f64, duration_ms: f64, now_ms: f64, framerate: f64) -> Option<f64> {
    if !start_ms.is_finite()
        || !duration_ms.is_finite()
        || duration_ms <= 0.0
        || !now_ms.is_finite()
    {
        return None;
    }
    let end = start_ms + duration_ms;
    if now_ms >= end {
        return None;
    }
    if !framerate.is_finite() || framerate <= 0.0 {
        return Some(end);
    }
    let interval = 1000.0 / framerate;
    let elapsed = (now_ms - start_ms).max(0.0);
    let frames = (elapsed / interval).floor() + 1.0;
    let next = start_ms + frames * interval;
    Some(next.min(end).max(now_ms))
}

/// Shared rounded-pill scrollbar with animation, layout, hit and paint logic.
#[derive(Debug, Clone, PartialEq)]
pub struct Scrollbar {
    spec: ScrollbarSpec,
    factor: f64,
    factor_from: f64,
    factor_to: f64,
    factor_start_ms: f64,
    factor_animating: bool,
    opacity: f64,
    opacity_from: f64,
    opacity_to: f64,
    opacity_start_ms: f64,
    opacity_animating: bool,
    pointer_near: bool,
    pointer_hover: bool,
    retract_at_ms: Option<f64>,
}

impl Scrollbar {
    pub fn new(spec: ScrollbarSpec) -> Self {
        let hidden = spec.visibility == ScrollbarVisibility::Auto && spec.retractible;
        Self {
            spec,
            factor: 0.0,
            factor_from: 0.0,
            factor_to: 0.0,
            factor_start_ms: 0.0,
            factor_animating: false,
            opacity: if hidden { 0.0 } else { 1.0 },
            opacity_from: if hidden { 0.0 } else { 1.0 },
            opacity_to: if hidden { 0.0 } else { 1.0 },
            opacity_start_ms: 0.0,
            opacity_animating: false,
            pointer_near: false,
            pointer_hover: false,
            retract_at_ms: None,
        }
    }

    pub fn spec(&self) -> &ScrollbarSpec {
        &self.spec
    }

    /// Current thin-to-wide proximity factor.
    pub fn factor(&self) -> f64 {
        self.factor
    }

    /// Current retractible visibility opacity.
    pub fn opacity(&self) -> f64 {
        self.opacity
    }

    pub fn retract_at_ms(&self) -> Option<f64> {
        self.retract_at_ms
    }

    pub fn is_animating(&self) -> bool {
        self.factor_animating || self.opacity_animating
    }

    fn set_factor_target(&mut self, target: f64, now_ms: f64) {
        if (target - self.factor_to).abs() <= f64::EPSILON {
            return;
        }
        self.factor_from = self.factor;
        self.factor_to = target;
        self.factor_start_ms = now_ms;
        if self.spec.metrics(0.0) == self.spec.metrics(1.0) {
            self.factor = target;
            self.factor_animating = false;
            return;
        }
        if self.spec.transition_ms <= 0.0 || (target - self.factor).abs() <= f64::EPSILON {
            self.factor = target;
            self.factor_animating = false;
        } else {
            self.factor_animating = true;
        }
    }

    fn show_now(&mut self) {
        self.opacity = 1.0;
        self.opacity_from = 1.0;
        self.opacity_to = 1.0;
        self.opacity_animating = false;
    }

    fn start_fade(&mut self, target: f64, start_ms: f64) {
        if (target - self.opacity).abs() <= f64::EPSILON {
            self.opacity = target;
            self.opacity_animating = false;
            return;
        }
        self.opacity_from = self.opacity;
        self.opacity_to = target;
        self.opacity_start_ms = start_ms;
        if self.spec.transition_ms <= 0.0 {
            self.opacity = target;
            self.opacity_animating = false;
        } else {
            self.opacity_animating = true;
        }
    }

    /// Update pointer proximity/hover state. Near or hovered scrollbars widen
    /// and wake an auto-retractible bar; leaving starts the idle deadline.
    pub fn set_pointer(&mut self, near: bool, hover: bool, now_ms: f64) {
        self.pointer_near = near;
        self.pointer_hover = hover;
        let target = if near || hover { 1.0 } else { 0.0 };
        self.set_factor_target(target, now_ms);
        if self.spec.visibility == ScrollbarVisibility::Auto && self.spec.retractible {
            if near || hover {
                self.show_now();
            } else if self.opacity > 0.0 && self.retract_at_ms.is_none() {
                self.retract_at_ms = Some(now_ms + self.spec.retract_delay_ms.max(0.0));
            }
        }
    }

    /// Wake an auto-retractible scrollbar after a scroll and restart its idle
    /// window.
    pub fn note_activity(&mut self, now_ms: f64) {
        if self.spec.visibility == ScrollbarVisibility::Auto && self.spec.retractible {
            self.show_now();
            self.retract_at_ms = Some(now_ms + self.spec.retract_delay_ms.max(0.0));
        }
    }

    /// Advance idle retraction and in-flight transitions to `now_ms`.
    pub fn tick(&mut self, now_ms: f64) {
        if self.spec.visibility == ScrollbarVisibility::Auto
            && self.spec.retractible
            && !(self.pointer_near || self.pointer_hover)
            && self
                .retract_at_ms
                .is_some_and(|deadline| now_ms >= deadline)
        {
            let deadline = self.retract_at_ms.take().unwrap_or(now_ms);
            self.start_fade(0.0, deadline);
        }
        if self.factor_animating {
            let duration = self.spec.transition_ms;
            if duration <= 0.0 {
                self.factor = self.factor_to;
                self.factor_animating = false;
            } else {
                let t = ((now_ms - self.factor_start_ms) / duration).clamp(0.0, 1.0);
                self.factor = self.factor_from + (self.factor_to - self.factor_from) * css_ease(t);
                if t >= 1.0 {
                    self.factor = self.factor_to;
                    self.factor_animating = false;
                }
            }
        }
        if self.opacity_animating {
            let duration = self.spec.transition_ms;
            if duration <= 0.0 {
                self.opacity = self.opacity_to;
                self.opacity_animating = false;
            } else {
                let t = ((now_ms - self.opacity_start_ms) / duration).clamp(0.0, 1.0);
                self.opacity =
                    self.opacity_from + (self.opacity_to - self.opacity_from) * css_ease(t);
                if t >= 1.0 {
                    self.opacity = self.opacity_to;
                    self.opacity_animating = false;
                }
            }
        }
    }

    /// Next timer or frame deadline needed to advance animations or retract.
    pub fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        let mut next: Option<f64> = None;
        let mut consider = |candidate: Option<f64>| {
            if let Some(candidate) = candidate {
                next = Some(match next {
                    Some(current) => current.min(candidate),
                    None => candidate,
                });
            }
        };
        if self.spec.visibility == ScrollbarVisibility::Auto
            && self.spec.retractible
            && !(self.pointer_near || self.pointer_hover)
            && self.opacity > 0.0
            && let Some(deadline) = self.retract_at_ms
        {
            consider(Some(deadline.max(now_ms)));
        }
        if self.factor_animating {
            consider(frame_deadline_ms(
                self.factor_start_ms,
                self.spec.transition_ms,
                now_ms,
                framerate,
            ));
        }
        if self.opacity_animating {
            consider(frame_deadline_ms(
                self.opacity_start_ms,
                self.spec.transition_ms,
                now_ms,
                framerate,
            ));
        }
        next
    }

    /// Pointer strip that can hover/proximity the rail, anchored at the rail's
    /// cross-axis edge and `proximity_px` wide/tall.
    pub fn hover_rect(&self, viewport: Rect) -> Rect {
        let orientation = self.spec.orientation;
        let axis_start = orientation.axis_start(viewport) + self.spec.margin;
        let axis_len = (orientation.axis_len(viewport) - 2.0 * self.spec.margin).max(0.0);
        let cross_end = orientation.cross_end(viewport) - self.spec.inset;
        let zone = self.spec.proximity_px.max(0.0);
        orientation.rect(axis_start, axis_len, cross_end - zone, zone)
    }

    fn viewport_geometry(&self, viewport: Rect, state: &ScrollState) -> Option<ScrollbarLayout> {
        let overflow = state.content > state.viewport && state.viewport > 0.0;
        let (visible, opacity) = match self.spec.visibility {
            ScrollbarVisibility::AlwaysVisible => (true, 1.0),
            ScrollbarVisibility::OverflowOnly => (overflow, 1.0),
            ScrollbarVisibility::Auto if !overflow => (false, 0.0),
            ScrollbarVisibility::Auto if !self.spec.retractible => (true, 1.0),
            ScrollbarVisibility::Auto => (self.opacity > 0.001, self.opacity),
        };
        if !visible {
            return None;
        }
        let orientation = self.spec.orientation;
        let axis_start = orientation.axis_start(viewport) + self.spec.margin;
        let axis_len = (orientation.axis_len(viewport) - 2.0 * self.spec.margin).max(0.0);
        if axis_len <= 0.0 || orientation.axis_len(viewport) <= 0.0 {
            return None;
        }
        let cross_end = orientation.cross_end(viewport) - self.spec.inset;
        let metrics = self.spec.metrics(self.factor);
        let track_width = self
            .spec
            .track
            .map(|track| track.width.max(metrics.width))
            .unwrap_or_else(|| self.spec.wide_width.max(metrics.width));
        if track_width <= 0.0 {
            return None;
        }
        let track = orientation.rect(axis_start, axis_len, cross_end - track_width, track_width);
        let ratio = if state.content > state.viewport && state.content > 0.0 {
            (state.viewport / state.content).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let min_length = self.spec.min_thumb_length.max(1.0).min(axis_len);
        let thumb_len = (axis_len * ratio).max(min_length).min(axis_len);
        let travel = (axis_len - thumb_len).max(0.0);
        let max_offset = state.max_offset();
        let axis_pos = if max_offset > 0.0 {
            axis_start + travel * (state.offset.clamp(0.0, max_offset) / max_offset).clamp(0.0, 1.0)
        } else {
            axis_start
        };
        let thumb = orientation.rect(
            axis_pos,
            thumb_len,
            cross_end - metrics.width,
            metrics.width,
        );
        let alpha = metrics.alpha.clamp(0.0, 1.0) * self.spec.colour.a.clamp(0.0, 1.0) * opacity;
        let colour = Paint::new(
            self.spec.colour.r,
            self.spec.colour.g,
            self.spec.colour.b,
            alpha,
        );
        Some(ScrollbarLayout {
            track,
            thumb,
            width: metrics.width,
            radius: metrics.radius,
            alpha,
            opacity,
            colour,
        })
    }

    /// Resolved visible geometry for the current animation state.
    pub fn layout(&self, viewport: Rect, state: &ScrollState) -> Option<ScrollbarLayout> {
        self.viewport_geometry(viewport, state)
    }

    pub fn is_visible(&self, viewport: Rect, state: &ScrollState) -> bool {
        self.layout(viewport, state).is_some()
    }

    /// Hit test for interactive sites. Purely visual scrollbars never hit.
    pub fn hit_test(
        &self,
        viewport: Rect,
        state: &ScrollState,
        point: Point,
    ) -> Option<ScrollbarHit> {
        if !self.spec.interactive {
            return None;
        }
        let layout = self.layout(viewport, state)?;
        if layout.opacity <= 0.01 {
            return None;
        }
        let inside = |rect: Rect| {
            point.x >= rect.x
                && point.x < rect.right()
                && point.y >= rect.y
                && point.y < rect.bottom()
        };
        if inside(layout.thumb) {
            Some(ScrollbarHit::Thumb)
        } else if inside(layout.track) {
            Some(ScrollbarHit::Track)
        } else {
            None
        }
    }

    fn axis_offset_for_pointer(
        &self,
        viewport: Rect,
        state: &ScrollState,
        pointer: Point,
        grab_offset: f64,
    ) -> Option<f64> {
        if !self.spec.interactive {
            return None;
        }
        let layout = self.layout(viewport, state)?;
        let max_offset = state.max_offset();
        if max_offset <= 0.0 {
            return Some(0.0);
        }
        let orientation = self.spec.orientation;
        let track_start = orientation.axis_start(layout.track);
        let track_len = orientation.axis_len(layout.track);
        let thumb_len = orientation.axis_len(layout.thumb);
        let travel = (track_len - thumb_len).max(0.0);
        if travel <= 0.0 {
            return Some(0.0);
        }
        let leading = orientation.point_axis(pointer) - grab_offset - track_start;
        let clamped = leading.clamp(0.0, travel);
        Some(clamped / travel * max_offset)
    }

    /// New offset while dragging a thumb grabbed `grab_offset` pixels from its
    /// leading edge.
    pub fn drag_offset(
        &self,
        viewport: Rect,
        state: &ScrollState,
        pointer: Point,
        grab_offset: f64,
    ) -> Option<f64> {
        self.axis_offset_for_pointer(viewport, state, pointer, grab_offset)
    }

    /// New offset for a click on the track, centring the thumb on `pointer`.
    pub fn track_click_offset(
        &self,
        viewport: Rect,
        state: &ScrollState,
        pointer: Point,
    ) -> Option<f64> {
        let layout = self.layout(viewport, state)?;
        let thumb_len = self.spec.orientation.axis_len(layout.thumb);
        self.axis_offset_for_pointer(viewport, state, pointer, thumb_len / 2.0)
    }

    /// Paint the scrollbar; returns the resolved geometry when visible.
    pub fn paint(
        &self,
        canvas: &Canvas,
        viewport: Rect,
        state: &ScrollState,
    ) -> Option<ScrollbarLayout> {
        let layout = self.layout(viewport, state)?;
        if let Some(track) = self.spec.track {
            let orientation = self.spec.orientation;
            let track_rect = orientation.rect(
                orientation.axis_start(layout.track),
                orientation.axis_len(layout.track),
                orientation.cross_end(layout.track) - track.width,
                track.width,
            );
            canvas.fill_rounded_rect_masked(
                track_rect,
                CornerRadii::uniform((track.width / 2.0).max(0.0)),
                Paint::new(
                    track.colour.r,
                    track.colour.g,
                    track.colour.b,
                    track.colour.a.clamp(0.0, 1.0) * layout.opacity,
                ),
            );
        }
        canvas.fill_rounded_rect_masked(
            layout.thumb,
            CornerRadii::uniform(layout.radius.max(0.0)),
            layout.colour,
        );
        if self.spec.overlay_cue {
            let (wash, overlap) = match self.spec.orientation {
                ScrollbarOrientation::Vertical => (
                    Rect::new(
                        layout.thumb.x - 3.0,
                        layout.thumb.y + 5.0,
                        8.0,
                        (layout.thumb.height - 10.0).max(0.0),
                    ),
                    Rect::new(
                        layout.thumb.x,
                        layout.thumb.y + 5.0,
                        layout.thumb.width,
                        (layout.thumb.height - 10.0).max(0.0),
                    ),
                ),
                ScrollbarOrientation::Horizontal => (
                    Rect::new(
                        layout.thumb.x + 5.0,
                        layout.thumb.y - 3.0,
                        (layout.thumb.width - 10.0).max(0.0),
                        8.0,
                    ),
                    Rect::new(
                        layout.thumb.x + 5.0,
                        layout.thumb.y,
                        (layout.thumb.width - 10.0).max(0.0),
                        layout.thumb.height,
                    ),
                ),
            };
            if wash.width > 0.0 && wash.height > 0.0 {
                canvas.fill_rect(
                    wash,
                    Paint::new(0.0, 0.0, 0.0, 44.0 / 255.0 * layout.opacity),
                );
            }
            if overlap.width > 0.0 && overlap.height > 0.0 {
                let cr = canvas.context();
                let _ = cr.save();
                cr.set_operator(cairo::Operator::Source);
                cr.set_source_rgba(
                    74.0 / 255.0,
                    74.0 / 255.0,
                    75.0 / 255.0,
                    173.0 / 255.0 * layout.opacity,
                );
                cr.rectangle(overlap.x, overlap.y, overlap.width, overlap.height);
                let _ = cr.fill();
                let _ = cr.restore();
            }
        }
        Some(layout)
    }
}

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
        assert!(notes.overlay_cue);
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
        assert_eq!(
            dock.metrics(1.0),
            ScrollbarMetrics {
                width: 7.0,
                alpha: 0.3,
                radius: 3.0
            }
        );
        assert!(!dock.overlay_cue);
        assert_eq!(dock.proximity_px, 24.0);
        let layout = Scrollbar::new(dock)
            .layout(viewport(), &overflow_state())
            .unwrap();
        assert_eq!(layout.thumb.width, 2.0);
        assert_eq!(layout.thumb.x, 200.0 - 8.0 - 2.0);
        assert_eq!(layout.track.width, 7.0);
        assert_eq!(layout.track.right(), 200.0 - 8.0);

        let custom = ScrollbarSpec {
            thin_width: 4.0,
            wide_width: 10.0,
            rest_radius: 2.0,
            wide_radius: 5.0,
            thin_alpha: 0.1,
            wide_alpha: 0.5,
            transition_ms: 0.0,
            ..dock
        };
        let thin = Scrollbar::new(custom)
            .layout(viewport(), &overflow_state())
            .unwrap();
        assert_eq!(thin.width, 4.0);
        assert_eq!(thin.radius, 2.0);
        assert!((thin.alpha - 0.1).abs() < 1e-9);
        let mut wide = Scrollbar::new(custom);
        wide.set_pointer(true, false, 0.0);
        let layout = wide.layout(viewport(), &overflow_state()).unwrap();
        assert_eq!(layout.width, 10.0);
        assert_eq!(layout.radius, 5.0);
        assert!((layout.alpha - 0.5).abs() < 1e-9);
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
        assert_eq!(hovered.next_deadline_ms(5000.0, 60.0), Some(6000.0));
        hovered.tick(6000.0);
        hovered.tick(6160.0);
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
    fn neutral_colours_track_presence_and_paint_opacity() {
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

        let with_track = ScrollbarSpec {
            track: Some(ScrollbarTrack {
                width: 8.0,
                colour: Paint::new(1.0, 1.0, 1.0, 0.1),
            }),
            ..ScrollbarSpec::dock_menu()
        };
        for (spec, expect_track) in [(with_track, true), (ScrollbarSpec::dock_menu(), false)] {
            let sb = Scrollbar::new(spec);
            let (surface, cr) = Canvas::new_surface(200, 200).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            let layout = sb.paint(&canvas, viewport(), &overflow_state()).unwrap();
            drop(cr);
            surface.flush();
            let track_pixel = pixel(&surface, layout.track.x as i32, 120);
            assert_eq!(track_pixel.3 > 0, expect_track);
            let thumb_pixel = pixel(
                &surface,
                (layout.thumb.x + layout.thumb.width / 2.0) as i32,
                (layout.thumb.y + layout.thumb.height / 2.0) as i32,
            );
            assert!(thumb_pixel.3 > 0);
            assert_eq!(thumb_pixel.0, thumb_pixel.1);
            assert_eq!(thumb_pixel.1, thumb_pixel.2);
        }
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
