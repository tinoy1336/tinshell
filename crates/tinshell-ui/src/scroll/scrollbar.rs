//! Overlay scrollbar metrics, fade and paint.
use super::*;

/// Former dock menu scrollbar defaults and the notes overlay hover strip.
pub const SCROLLBAR_NEAR_PX: f64 = 24.0;
pub const SCROLLBAR_THIN_WIDTH: f64 = 2.0;
pub const SCROLLBAR_THIN_ALPHA: f64 = 0.22;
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

/// One resolved thin-strip shape for a scrollbar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarMetrics {
    pub width: f64,
    pub alpha: f64,
    pub radius: f64,
}

/// Site configuration for the shared thin-strip scrollbar.
///
/// The painted surface is only the rounded neutral thumb strip at
/// `thin_width`/`thin_alpha`/`rest_radius`; proximity factor is retained for
/// callers that schedule hover redraws but never widens or adds a track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarSpec {
    pub orientation: ScrollbarOrientation,
    pub visibility: ScrollbarVisibility,
    pub retractible: bool,
    pub interactive: bool,
    pub thin_width: f64,
    /// Interactive hit-band width across the rail; zero uses the thin width.
    pub hit_width: f64,
    pub rest_radius: f64,
    pub inset: f64,
    pub margin: f64,
    pub min_thumb_length: f64,
    pub colour: Paint,
    pub thin_alpha: f64,
    pub transition_ms: f64,
    pub proximity_px: f64,
    pub retract_delay_ms: f64,
}

impl Default for ScrollbarSpec {
    fn default() -> Self {
        Self::notes()
    }
}

impl ScrollbarSpec {
    /// Notes strip scrollbar: thin neutral pill, hover/scroll visibility with
    /// a one second idle window. Pass the whole card rect as the viewport so
    /// the 8 px inset and margin reproduce notes' rail position.
    pub fn notes() -> Self {
        Self {
            orientation: ScrollbarOrientation::Vertical,
            visibility: ScrollbarVisibility::Auto,
            retractible: true,
            interactive: false,
            thin_width: SCROLLBAR_THIN_WIDTH,
            hit_width: 0.0,
            rest_radius: 1.0,
            inset: SCROLLBAR_RIGHT_INSET,
            margin: SCROLLBAR_RIGHT_INSET,
            min_thumb_length: SCROLLBAR_MIN_THUMB,
            colour: Paint::new(1.0, 1.0, 1.0, 1.0),
            thin_alpha: SCROLLBAR_THIN_ALPHA,
            transition_ms: SCROLLBAR_TRANSITION_MS,
            proximity_px: SCROLLBAR_NOTES_HOVER_PX,
            retract_delay_ms: SCROLLBAR_HIDE_DELAY_MS,
        }
    }

    /// Dock menu strip scrollbar: always visible on overflow with a 24 px
    /// proximity zone, thin neutral thumb only and no track or expansion.
    pub fn dock_menu() -> Self {
        Self {
            orientation: ScrollbarOrientation::Vertical,
            visibility: ScrollbarVisibility::OverflowOnly,
            retractible: false,
            interactive: false,
            thin_width: SCROLLBAR_THIN_WIDTH,
            hit_width: 0.0,
            rest_radius: 1.0,
            inset: SCROLLBAR_RIGHT_INSET,
            margin: SCROLLBAR_RIGHT_INSET,
            min_thumb_length: SCROLLBAR_MIN_THUMB,
            colour: Paint::new(1.0, 1.0, 1.0, 1.0),
            thin_alpha: SCROLLBAR_THIN_ALPHA,
            transition_ms: SCROLLBAR_TRANSITION_MS,
            proximity_px: SCROLLBAR_NEAR_PX,
            retract_delay_ms: 0.0,
        }
    }

    /// Resolved single thin-strip metrics. `factor` is accepted for callers
    /// tracking proximity but never changes the strip shape.
    pub fn metrics(&self, _factor: f64) -> ScrollbarMetrics {
        ScrollbarMetrics {
            width: self.thin_width,
            alpha: self.thin_alpha,
            radius: self.rest_radius,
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
    /// Thin rail rectangle used for track hits and pointer math.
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
    let mut next = start_ms + frames * interval;
    if next <= now_ms {
        next = (now_ms + interval).min(end);
    }
    Some(next.clamp(now_ms, end))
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
        if metrics.width <= 0.0 {
            return None;
        }
        let track = orientation.rect(
            axis_start,
            axis_len,
            cross_end - metrics.width,
            metrics.width,
        );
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

    /// Cross-axis hit band covering the rail, clamped to the viewport edge.
    pub fn hit_rect(&self, viewport: Rect, state: &ScrollState) -> Option<Rect> {
        if !self.spec.interactive {
            return None;
        }
        let layout = self.layout(viewport, state)?;
        if layout.opacity <= 0.01 {
            return None;
        }
        let band = self.spec.hit_width.max(layout.width);
        match self.spec.orientation {
            ScrollbarOrientation::Vertical => {
                let center = layout.track.x + layout.width / 2.0;
                let left = (center - band / 2.0).clamp(viewport.x, viewport.right());
                let right = (center + band / 2.0).clamp(left, viewport.right());
                Some(Rect::new(
                    left,
                    layout.track.y,
                    right - left,
                    layout.track.height,
                ))
            }
            ScrollbarOrientation::Horizontal => {
                let center = layout.track.y + layout.track.height / 2.0;
                let top = (center - band / 2.0).clamp(viewport.y, viewport.bottom());
                let bottom = (center + band / 2.0).clamp(top, viewport.bottom());
                Some(Rect::new(
                    layout.track.x,
                    top,
                    layout.track.width,
                    bottom - top,
                ))
            }
        }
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
        let hit = self.hit_rect(viewport, state)?;
        let inside = |rect: Rect| {
            point.x >= rect.x
                && point.x < rect.right()
                && point.y >= rect.y
                && point.y < rect.bottom()
        };
        let in_band = inside(hit);
        if !in_band {
            return None;
        }
        let axis_start = self.spec.orientation.axis_start(layout.thumb);
        let axis_end = axis_start + self.spec.orientation.axis_len(layout.thumb);
        let point_axis = self.spec.orientation.point_axis(point);
        if point_axis >= axis_start && point_axis < axis_end {
            Some(ScrollbarHit::Thumb)
        } else if inside(layout.track) || in_band {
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

    /// Paint the thin neutral scrollbar strip; returns resolved geometry.
    pub fn paint(
        &self,
        canvas: &Canvas,
        viewport: Rect,
        state: &ScrollState,
    ) -> Option<ScrollbarLayout> {
        let layout = self.layout(viewport, state)?;
        canvas.fill_rounded_rect_masked(
            layout.thumb,
            CornerRadii::uniform(layout.radius.max(0.0)),
            layout.colour,
        );
        Some(layout)
    }
}
