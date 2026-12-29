//! Panel ownership, auto-close policy and pointer/touch routing for the dock surface.

use std::collections::BTreeSet;

use tinshell_ui::InputSource;
use tinshell_window::InputRegion;

use crate::config::DockConfig;
use crate::layout::Axis;
pub use crate::region::CaptureAxes;
use crate::region::{
    CaptureRegion, CaptureShape, band_capture_shape, compile_capture_region, panel_capture_shape,
};
use crate::row::DockRow;

/// What opened the currently open panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelOrigin {
    Pointer,
    Touch,
}

/// Single-open panel state shared by the row's applets.
#[derive(Debug, Clone, Default)]
pub struct PanelHub {
    current: Option<String>,
    origin: Option<PanelOrigin>,
}

impl PanelHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_panel(&mut self, name: impl Into<String>, origin: PanelOrigin) -> Option<String> {
        let previous = self.current.take();
        self.current = Some(name.into());
        self.origin = Some(origin);
        previous
    }

    pub fn close_open_panel(&mut self) -> Option<String> {
        self.current.take()
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn origin(&self) -> Option<PanelOrigin> {
        self.origin
    }

    pub fn set_origin(&mut self, origin: PanelOrigin) {
        self.origin = Some(origin);
    }

    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }
}

/// Tablet and touch span configuration for the panel auto-close policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoCloseSpans {
    pub tablet_ms: f64,
    pub touch_ms: f64,
}

/// Close delay that applies to the open panel, or none when the panel has its
/// own pointer-leave close path.
pub fn auto_close_delay(origin: PanelOrigin, tablet: bool, spans: AutoCloseSpans) -> Option<f64> {
    if tablet && spans.tablet_ms > 0.0 {
        return Some(spans.tablet_ms);
    }
    if origin == PanelOrigin::Touch && spans.touch_ms > 0.0 {
        return Some(spans.touch_ms);
    }
    None
}

/// Host policy that closes panels a finger or tablet opened.
#[derive(Debug, Clone)]
pub struct PanelAutoClose {
    spans: AutoCloseSpans,
    panel_open: bool,
    origin: PanelOrigin,
    tablet: bool,
    touch_held: bool,
    timer_delay_ms: Option<f64>,
    deadline_ms: Option<f64>,
    fired: u32,
}

impl PanelAutoClose {
    pub fn new(tablet_close_ms: f64, touch_close_ms: f64) -> Self {
        Self {
            spans: AutoCloseSpans {
                tablet_ms: tablet_close_ms,
                touch_ms: touch_close_ms,
            },
            panel_open: false,
            origin: PanelOrigin::Pointer,
            tablet: false,
            touch_held: false,
            timer_delay_ms: None,
            deadline_ms: None,
            fired: 0,
        }
    }

    pub fn panel_open(&self) -> bool {
        self.panel_open
    }

    pub fn origin(&self) -> PanelOrigin {
        self.origin
    }

    pub fn tablet(&self) -> bool {
        self.tablet
    }

    pub fn timer_delay_ms(&self) -> Option<f64> {
        self.timer_delay_ms
    }

    pub fn deadline_ms(&self) -> Option<f64> {
        self.deadline_ms
    }

    pub fn fired(&self) -> u32 {
        self.fired
    }

    pub fn touch_held(&self) -> bool {
        self.touch_held
    }

    fn evaluate(&mut self, now_ms: f64) {
        let delay = if self.panel_open {
            auto_close_delay(self.origin, self.tablet, self.spans)
        } else {
            None
        };
        if self.touch_held {
            self.timer_delay_ms = delay;
            self.deadline_ms = None;
            return;
        }
        if self.timer_delay_ms == delay && self.deadline_ms.is_some() {
            return;
        }
        if delay.is_none() {
            self.timer_delay_ms = None;
            self.deadline_ms = None;
            return;
        }
        self.timer_delay_ms = delay;
        self.deadline_ms = delay.map(|span| now_ms + span);
    }

    pub fn set_panel_state(&mut self, open: bool, origin: PanelOrigin, now_ms: f64) {
        self.panel_open = open;
        self.origin = origin;
        if !open {
            self.timer_delay_ms = None;
            self.deadline_ms = None;
            return;
        }
        self.evaluate(now_ms);
    }

    pub fn set_tablet(&mut self, tablet: bool, now_ms: f64) {
        self.tablet = tablet;
        self.evaluate(now_ms);
    }

    pub fn set_touch_held(&mut self, held: bool, now_ms: f64) {
        if self.touch_held == held {
            return;
        }
        self.touch_held = held;
        if self.panel_open {
            self.evaluate(now_ms);
        }
    }

    /// Restart the close span after a finger interacts with the panel.
    pub fn note_touch_interaction(&mut self, now_ms: f64) -> bool {
        if !self.panel_open || self.touch_held {
            return false;
        }
        let Some(delay) = auto_close_delay(self.origin, self.tablet, self.spans) else {
            return false;
        };
        self.timer_delay_ms = Some(delay);
        self.deadline_ms = Some(now_ms + delay);
        true
    }

    /// Fire the close timer when due. Returns true when a simulated pointer
    /// leave should run; a guard that keeps the panel open re-arms the timer.
    pub fn tick(&mut self, now_ms: f64) -> bool {
        if self.touch_held {
            return false;
        }
        let Some(deadline) = self.deadline_ms else {
            return false;
        };
        if now_ms < deadline {
            return false;
        }
        self.fired += 1;
        self.deadline_ms = None;
        self.timer_delay_ms = None;
        if self.panel_open {
            self.evaluate(now_ms);
        }
        true
    }

    pub fn info(&self) -> String {
        let timer = match (self.timer_delay_ms, self.deadline_ms) {
            (Some(delay), Some(_)) => format!("armed({delay})"),
            _ => "idle".to_string(),
        };
        format!(
            "panelOpen={} origin={} tablet={} panelCloseTimer={} tabletCloseMs={} touchCloseMs={} panelCloseFired={}",
            if self.panel_open { 1 } else { 0 },
            match self.origin {
                PanelOrigin::Pointer => "pointer",
                PanelOrigin::Touch => "touch",
            },
            if self.tablet { 1 } else { 0 },
            timer,
            self.spans.tablet_ms,
            self.spans.touch_ms,
            self.fired
        )
    }
}

/// Tracks which logical devices belong to a touchscreen so their emulated
/// pointer events are routed as touch.
#[derive(Debug, Clone, Default)]
pub struct TouchDevices {
    screen_devices: BTreeSet<u64>,
}

impl TouchDevices {
    pub fn new() -> Self {
        Self::default()
    }

    /// Classify one event. A touch event or an event from a known screen
    /// device is classified as touch for the rest of the process.
    pub fn classify(
        &mut self,
        device: Option<u64>,
        source: InputSource,
        is_touch_event_type: bool,
    ) -> InputSource {
        if source == InputSource::Touch || is_touch_event_type {
            if let Some(id) = device {
                self.screen_devices.insert(id);
            }
            return InputSource::Touch;
        }
        if device.is_some_and(|id| self.screen_devices.contains(&id)) {
            return InputSource::Touch;
        }
        InputSource::Pointer
    }

    pub fn is_screen_device(&self, device: u64) -> bool {
        self.screen_devices.contains(&device)
    }
}

/// Delay before a hover enter opens a panel; a press inside this window cancels it.
pub const ENTER_OPEN_DELAY_MS: f64 = 60.0;

/// A leave and re-enter inside this span is a sweep across the gaps between
/// circular capture regions, not a fresh pointer enter.
pub const SWEEP_GAP_MS: f64 = 250.0;

/// Routed surface events the host forwards to applets and panels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteEvent {
    HoverEnter(String),
    HoverLeave(String),
    Enter(String),
    Leave(String),
    Motion(String),
    PressOpen {
        name: String,
        from_touch: bool,
        origin: PanelOrigin,
    },
}

/// A hover enter waiting out the first-tap guard before it opens a panel.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingEnterOpen {
    pub target: String,
    pub x: f64,
    pub y: f64,
    pub deadline_ms: f64,
}

struct MotionGuard {
    x: f64,
    y: f64,
    now_ms: f64,
    from_touch: bool,
    same_point: bool,
    touch_blocked: bool,
    suppressed: bool,
}

impl MotionGuard {
    fn allowed(&self) -> bool {
        !self.from_touch && !self.touch_blocked && !self.same_point && !self.suppressed
    }
    fn cursor_can_open(&self) -> bool {
        self.same_point && !self.touch_blocked && !self.suppressed
    }
}

/// Router state for the dock's shared row surface.
#[derive(Debug, Clone)]
pub struct SurfaceRouter {
    pub axes: CaptureAxes,
    pub band_start: f64,
    pub band_len: f64,
    pub band_applied_start: f64,
    pub band_applied_len: f64,
    /// Full reveal envelope pinned for the layer; settling never shrinks past it.
    pub band_allocation: Option<(f64, f64)>,
    pub ghosted: bool,
    pub band_frozen: bool,
    pub last_pointer: Option<(f64, f64)>,
    pub hover_target: Option<String>,
    pub last_leave: Option<(f64, f64, f64)>,
    pub pending_open: Option<String>,
    pub last_geometry_commit_ms: f64,
    pub last_in_bounds_motion_ms: f64,
    pub touch_press_at_ms: Option<f64>,
    pub now_ms: f64,
    pub focused: bool,
    pub enter_open: Option<PendingEnterOpen>,
}

impl SurfaceRouter {
    pub fn new(axes: CaptureAxes) -> Self {
        Self {
            axes,
            band_start: 0.0,
            band_len: 0.0,
            band_applied_start: 0.0,
            band_applied_len: 0.0,
            band_allocation: None,
            ghosted: false,
            band_frozen: false,
            last_pointer: None,
            hover_target: None,
            last_leave: None,
            pending_open: None,
            last_geometry_commit_ms: -1_000_000.0,
            last_in_bounds_motion_ms: -1_000_000.0,
            touch_press_at_ms: None,
            now_ms: 0.0,
            focused: false,
            enter_open: None,
        }
    }

    pub fn cancel_enter_open(&mut self) {
        self.enter_open = None;
    }

    fn schedule_enter_open(&mut self, target: &str, x: f64, y: f64, now_ms: f64) {
        self.enter_open = Some(PendingEnterOpen {
            target: target.to_string(),
            x,
            y,
            deadline_ms: now_ms + ENTER_OPEN_DELAY_MS,
        });
    }

    /// Initialize the band from the row's displayed entries.
    pub fn attach(&mut self, row: &DockRow, config: &DockConfig, now_ms: f64) {
        self.axes = CaptureAxes::from_geometry(row.geometry());
        self.now_ms = now_ms;
        self.band_allocation = None;
        let icon_size = config.layout.icon_size;
        if let Some((start, end)) = compute_band(row, icon_size) {
            self.apply_band_exact(start, end - start, now_ms);
        } else {
            self.apply_band_exact(0.0, icon_size, now_ms);
        }
    }

    pub fn in_bounds(&self, row: &DockRow, config: &DockConfig, x: f64, y: f64) -> bool {
        let height = config.layout.pill_height;
        let (w, h) = match row.geometry().grow_axis {
            Axis::Y => (self.band_len, height),
            Axis::X => (height, self.band_len),
        };
        x >= 0.0 && y >= 0.0 && x < w && y < h
    }

    fn icon_xy(&self, row: &DockRow, config: &DockConfig, slot: f64) -> (f64, f64) {
        let size = config.layout.icon_size;
        let height = config.layout.pill_height;
        let fx = (slot - self.band_start).round();
        let flush = if row.geometry().grow_dir < 0 {
            height - size
        } else {
            0.0
        };
        match row.geometry().grow_axis {
            Axis::Y => (fx, flush.round()),
            Axis::X => (flush.round(), fx),
        }
    }

    fn entry_visible(entry: &crate::row::RowEntry) -> bool {
        !entry.hidden && !entry.suppressed && entry.appear > 0.001
    }

    fn entry_capture_shape(
        &self,
        row: &DockRow,
        config: &DockConfig,
        entry: &crate::row::RowEntry,
    ) -> CaptureShape {
        let size = config.layout.icon_size;
        let height = config.layout.pill_height;
        let (x, y) = self.icon_xy(row, config, entry.slot);
        if entry.panel_open {
            let oh = entry.region_oh.clamp(size, height);
            let row_offset = if row.geometry().row_axis == Axis::X {
                x
            } else {
                y
            };
            panel_capture_shape(
                self.axes,
                row.geometry().grow_dir,
                height,
                row_offset,
                oh,
                size,
            )
        } else {
            CaptureShape::Disc { x, y, d: size }
        }
    }

    /// Current capture shapes: closed applet discs and open panel stadiums.
    pub fn capture_shapes(&self, row: &DockRow, config: &DockConfig) -> Vec<CaptureShape> {
        if self.ghosted {
            return Vec::new();
        }
        row.entries()
            .iter()
            .filter(|entry| Self::entry_visible(entry))
            .map(|entry| self.entry_capture_shape(row, config, entry))
            .collect()
    }

    pub fn capture_region(&self, row: &DockRow, config: &DockConfig) -> CaptureRegion {
        compile_capture_region(&self.capture_shapes(row, config), self.axes)
    }

    /// Painted pill strip span in surface-local row coordinates, matching the
    /// backdrop renderer so the input band follows the visible capsule.
    fn strip_span(&self, row: &DockRow, config: &DockConfig) -> (f64, f64) {
        let icon_size = config.layout.icon_size;
        if let Some((start, end)) = row.hide_show_pill_span() {
            let a = (start - self.band_start).clamp(0.0, self.band_len);
            let b = (end - self.band_start).clamp(a, self.band_len);
            return (a, b - a);
        }
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for entry in row.entries() {
            if entry.hidden || (entry.suppressed && entry.appear <= 0.001) {
                continue;
            }
            let local = entry.slot - self.band_start;
            start = start.min(local);
            end = end.max(local + icon_size);
        }
        if !start.is_finite() {
            return (0.0, self.band_len);
        }
        let a = start.clamp(0.0, self.band_len);
        let b = end.clamp(a, self.band_len);
        (a, b - a)
    }

    /// Input region for the pill: applet capture shapes plus the full painted
    /// band, so gaps, disc corners and rounded caps swallow pointer and touch
    /// events without producing applet hits.
    pub fn input_region(&self, row: &DockRow, config: &DockConfig) -> InputRegion {
        let mut region = self.capture_region(row, config).input_region();
        if self.ghosted {
            return region;
        }
        let (start, len) = self.strip_span(row, config);
        if len > 0.0 {
            let shape = band_capture_shape(
                self.axes,
                row.geometry().grow_dir,
                config.layout.pill_height,
                start,
                len,
                config.layout.icon_size,
            );
            compile_capture_region(&[shape], self.axes).union_into(&mut region);
        }
        region
    }

    pub fn capture_at(
        &self,
        row: &DockRow,
        config: &DockConfig,
        x: f64,
        y: f64,
    ) -> (bool, Option<String>) {
        match self.hit(row, config, x, y) {
            Some(name) => (true, Some(name)),
            None => (false, None),
        }
    }

    pub fn hit(&self, row: &DockRow, config: &DockConfig, x: f64, y: f64) -> Option<String> {
        if self.ghosted || row.blocks_interaction() {
            return None;
        }
        for entry in row.entries().iter().rev() {
            if !Self::entry_visible(entry) {
                continue;
            }
            let shape = self.entry_capture_shape(row, config, entry);
            if compile_capture_region(&[shape], self.axes).contains(x, y) {
                return Some(entry.name.clone());
            }
        }
        None
    }

    fn apply_band_exact(&mut self, start: f64, len: f64, now_ms: f64) {
        self.band_start = start;
        self.band_len = len;
        self.band_applied_start = start;
        self.band_applied_len = len;
        self.note_geometry_commit(now_ms);
    }

    fn with_allocation(&self, start: f64, end: f64) -> (f64, f64) {
        match self.band_allocation {
            Some((allocation_start, allocation_end)) => {
                (start.min(allocation_start), end.max(allocation_end))
            }
            None => (start, end),
        }
    }

    /// Pin the full overflow reveal envelope as the layer band floor.
    pub fn pin_allocation(&mut self, start: f64, end: f64, now_ms: f64) {
        self.update_allocation(start, end, now_ms, true);
    }

    /// Refresh the allocation envelope; growth applies immediately while
    /// shrinkage can wait until the row settles.
    pub fn refresh_allocation(&mut self, start: f64, end: f64, now_ms: f64, allow_shrink: bool) {
        self.update_allocation(start, end, now_ms, allow_shrink);
    }

    fn update_allocation(&mut self, start: f64, end: f64, now_ms: f64, allow_shrink: bool) {
        if end <= start {
            return;
        }
        let (start, end) = match self.band_allocation {
            Some((old_start, old_end)) if !allow_shrink => {
                if start >= old_start && end <= old_end {
                    (old_start, old_end)
                } else {
                    (start.min(old_start), end.max(old_end))
                }
            }
            _ => (start, end),
        };
        if self.band_allocation == Some((start, end)) {
            return;
        }
        self.band_allocation = Some((start, end));
        if start != self.band_applied_start || end - start != self.band_applied_len {
            self.apply_band_exact(start, end - start, now_ms);
        }
    }

    pub fn note_geometry_commit(&mut self, now_ms: f64) {
        self.last_geometry_commit_ms = now_ms;
    }

    /// Extend the applied band to a reveal target before animation starts.
    pub fn provision_band(&mut self, start: f64, end: f64, now_ms: f64) {
        if end <= start {
            return;
        }
        let (start, end) = self.with_allocation(start, end);
        if start < self.band_applied_start || end > self.band_applied_start + self.band_applied_len
        {
            self.apply_band_exact(start, end - start, now_ms);
        }
    }

    /// Eagerly extend the band to cover displayed entries; pure shrinks wait
    /// for `settle_band`.
    pub fn recompute_band(&mut self, row: &DockRow, config: &DockConfig, now_ms: f64) {
        if self.band_frozen || self.ghosted {
            return;
        }
        let Some((start, end)) = compute_band(row, config.layout.icon_size) else {
            return;
        };
        let (start, end) = self.with_allocation(start, end);
        let applied_end = self.band_applied_start + self.band_applied_len;
        if start < self.band_applied_start || end > applied_end {
            self.apply_band_exact(start, end - start, now_ms);
        }
    }

    pub fn settle_band(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        now_ms: f64,
    ) -> Vec<RouteEvent> {
        if self.band_frozen {
            return Vec::new();
        }
        if let Some((start, end)) = compute_band(row, config.layout.icon_size) {
            let (start, end) = self.with_allocation(start, end);
            let len = end - start;
            if start != self.band_applied_start || len != self.band_applied_len {
                self.apply_band_exact(start, len, now_ms);
            }
        }
        let mut events = Vec::new();
        if let Some((px, py)) = self.last_pointer {
            let next = if self.in_bounds(row, config, px, py) {
                self.hit(row, config, px, py)
            } else {
                None
            };
            if next != self.hover_target {
                if let Some(old) = self.hover_target.take() {
                    events.push(RouteEvent::Leave(old.clone()));
                    events.push(RouteEvent::HoverLeave(old));
                }
                self.cancel_enter_open();
                self.hover_target = next.clone();
                if let Some(name) = next {
                    if self.indicators_may_latch(config, px, py) {
                        events.push(RouteEvent::HoverEnter(name.clone()));
                    }
                    if self.hover_open_allowed(config, px, py, Some((px, py)), false) {
                        self.schedule_enter_open(&name, px, py, now_ms);
                    } else {
                        events.push(RouteEvent::Motion(name));
                    }
                }
            }
        }
        events
    }

    pub fn collapse_to_slot(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        name: &str,
        now_ms: f64,
    ) {
        self.cancel_enter_open();
        if let Some(entry) = row.entry(name) {
            self.note_geometry_commit(now_ms);
            self.band_frozen = true;
            self.apply_band_exact(entry.slot, config.layout.icon_size, now_ms);
        }
    }

    pub fn set_band_frozen(&mut self, frozen: bool) {
        self.band_frozen = frozen;
    }

    pub fn set_ghosted(&mut self, ghosted: bool, now_ms: f64) {
        self.ghosted = ghosted;
        if ghosted {
            self.cancel_enter_open();
        }
        if ghosted {
            self.note_geometry_commit(now_ms);
        }
    }

    pub fn forget_pointer(&mut self) {
        self.last_pointer = None;
    }

    pub fn note_touch_press(&mut self, now_ms: f64) {
        self.touch_press_at_ms = Some(now_ms);
    }

    pub fn clear_touch_press(&mut self) {
        self.touch_press_at_ms = None;
    }

    fn touch_hover_blocked(&self, now_ms: f64) -> bool {
        self.touch_press_at_ms
            .is_some_and(|at| now_ms - at < 2500.0)
    }

    fn open_suppressed(&self, now_ms: f64, config: &DockConfig) -> bool {
        if self.last_in_bounds_motion_ms >= self.last_geometry_commit_ms {
            return false;
        }
        now_ms - self.last_geometry_commit_ms < config.timing.leave_grace.max(0.0)
    }

    fn hover_open_allowed(
        &self,
        config: &DockConfig,
        x: f64,
        y: f64,
        prev: Option<(f64, f64)>,
        from_touch: bool,
    ) -> bool {
        if from_touch || self.touch_hover_blocked(self.now_ms) {
            return false;
        }
        if prev.is_some_and(|(px, py)| (x - px).abs() < 0.5 && (y - py).abs() < 0.5) {
            return false;
        }
        if self.open_suppressed(self.now_ms, config) {
            return false;
        }
        true
    }

    fn indicators_may_latch(&self, config: &DockConfig, x: f64, y: f64) -> bool {
        if !self.open_suppressed(self.now_ms, config) {
            return true;
        }
        self.last_pointer
            .is_some_and(|(px, py)| (x - px).abs() >= 0.5 || (y - py).abs() >= 0.5)
    }

    /// Drop the hover target and pointer sample so the next motion over the
    /// same applet can open it after a menu releases its pinned panel.
    pub fn clear_hover_target(&mut self) {
        self.cancel_enter_open();
        self.pending_open = None;
        self.hover_target = None;
        self.last_pointer = None;
    }

    fn force_leave(&mut self) -> Vec<RouteEvent> {
        self.cancel_enter_open();
        self.pending_open = None;
        self.last_pointer = None;
        let mut events = Vec::new();
        if let Some(old) = self.hover_target.take() {
            events.push(RouteEvent::Leave(old.clone()));
            events.push(RouteEvent::HoverLeave(old));
        }
        events
    }

    fn begin_hover_route(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        x: f64,
        y: f64,
        source: InputSource,
        now_ms: f64,
    ) -> Result<bool, Vec<RouteEvent>> {
        self.now_ms = now_ms;
        let from_touch = source == InputSource::Touch;
        if !self.in_bounds(row, config, x, y) {
            return Err(if from_touch {
                Vec::new()
            } else {
                self.force_leave()
            });
        }
        if from_touch {
            return Err(Vec::new());
        }
        Ok(from_touch)
    }

    pub fn route_enter(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        x: f64,
        y: f64,
        source: InputSource,
        now_ms: f64,
    ) -> Vec<RouteEvent> {
        let from_touch = match self.begin_hover_route(row, config, x, y, source, now_ms) {
            Ok(from_touch) => from_touch,
            Err(events) => return events,
        };
        let leave = self.last_leave.take().filter(|(_, _, at)| {
            !from_touch && now_ms - *at >= 0.0 && now_ms - *at <= SWEEP_GAP_MS
        });
        let crossing =
            leave.is_some_and(|(lx, ly, _)| (x - lx).abs() >= 0.5 || (y - ly).abs() >= 0.5);
        if crossing {
            self.last_in_bounds_motion_ms = now_ms;
        }
        let prev = self
            .last_pointer
            .or_else(|| leave.map(|(lx, ly, _)| (lx, ly)));
        let allow_open = self.hover_open_allowed(config, x, y, prev, from_touch);
        let next = self.hit(row, config, x, y);
        let mut events = Vec::new();
        if next != self.hover_target
            && let Some(old) = self.hover_target.take()
        {
            events.push(RouteEvent::Leave(old.clone()));
            events.push(RouteEvent::HoverLeave(old));
            self.cancel_enter_open();
        }
        self.hover_target = next;
        if !from_touch {
            self.last_pointer = Some((x, y));
        }
        self.pending_open = if allow_open {
            None
        } else {
            self.hover_target.clone()
        };
        if let Some(target) = self.hover_target.clone() {
            if self.indicators_may_latch(config, x, y) {
                events.push(RouteEvent::HoverEnter(target.clone()));
            }
            if crossing && allow_open {
                events.push(RouteEvent::Enter(target));
            } else if allow_open {
                self.schedule_enter_open(&target, x, y, now_ms);
            } else {
                events.push(RouteEvent::Motion(target));
            }
        }
        events
    }

    pub fn route_motion(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        x: f64,
        y: f64,
        source: InputSource,
        now_ms: f64,
    ) -> Vec<RouteEvent> {
        let from_touch = match self.begin_hover_route(row, config, x, y, source, now_ms) {
            Ok(from_touch) => from_touch,
            Err(events) => return events,
        };
        let prev = self.last_pointer;
        self.last_pointer = Some((x, y));
        self.last_in_bounds_motion_ms = now_ms;
        let target = self.hit(row, config, x, y);
        self.last_leave = None;
        let guard = MotionGuard {
            x,
            y,
            now_ms,
            from_touch,
            same_point: prev.is_some_and(|(px, py)| (x - px).abs() < 0.5 && (y - py).abs() < 0.5),
            touch_blocked: self.touch_hover_blocked(now_ms),
            suppressed: self.open_suppressed(now_ms, config),
        };
        if target != self.hover_target {
            self.motion_change_target(row, target, &guard)
        } else if let Some(name) = target {
            self.motion_same_target(row, &name, &guard)
        } else {
            Vec::new()
        }
    }
    fn motion_change_target(
        &mut self,
        row: &DockRow,
        target: Option<String>,
        guard: &MotionGuard,
    ) -> Vec<RouteEvent> {
        let mut events = Vec::new();
        if let Some(old) = self.hover_target.take() {
            events.push(RouteEvent::Leave(old.clone()));
            events.push(RouteEvent::HoverLeave(old));
        }
        self.hover_target = target.clone();
        self.pending_open = None;
        self.cancel_enter_open();
        let Some(name) = target else {
            return events;
        };
        events.push(RouteEvent::HoverEnter(name.clone()));
        if guard.allowed() {
            events.push(RouteEvent::Enter(name));
            return events;
        }
        let panel_open = row.entry(&name).is_some_and(|entry| entry.panel_open);
        if !guard.from_touch && !panel_open {
            if guard.cursor_can_open() {
                self.schedule_enter_open(&name, guard.x, guard.y, guard.now_ms);
            } else {
                self.pending_open = Some(name.clone());
            }
        }
        events.push(RouteEvent::Motion(name));
        events
    }
    fn motion_same_target(
        &mut self,
        row: &DockRow,
        name: &str,
        guard: &MotionGuard,
    ) -> Vec<RouteEvent> {
        let mut events = Vec::new();
        if self.pending_open.as_deref() == Some(name) && guard.allowed() {
            self.pending_open = None;
            events.push(RouteEvent::HoverEnter(name.to_string()));
            events.push(RouteEvent::Enter(name.to_string()));
            return events;
        }
        let panel_open = row.entry(name).is_some_and(|entry| entry.panel_open);
        if !guard.from_touch && !panel_open {
            if guard.allowed() || guard.cursor_can_open() {
                self.pending_open = None;
                if self.enter_open.is_none() {
                    self.schedule_enter_open(name, guard.x, guard.y, guard.now_ms);
                }
            } else {
                self.pending_open = Some(name.to_string());
            }
        }
        events.push(RouteEvent::Motion(name.to_string()));
        events
    }

    pub fn route_leave(&mut self, source: InputSource, now_ms: f64) -> Vec<RouteEvent> {
        self.now_ms = now_ms;
        if source == InputSource::Touch {
            return Vec::new();
        }
        if let Some((x, y)) = self.last_pointer {
            self.last_leave = Some((x, y, now_ms));
        }
        self.force_leave()
    }

    pub fn route_press(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        x: f64,
        y: f64,
        source: InputSource,
        now_ms: f64,
    ) -> Vec<RouteEvent> {
        self.now_ms = now_ms;
        self.cancel_enter_open();
        self.pending_open = None;
        if !self.in_bounds(row, config, x, y) {
            return Vec::new();
        }
        let from_touch = source == InputSource::Touch;
        self.touch_press_at_ms = if from_touch { Some(now_ms) } else { None };
        // A finger is not a cursor: drop any pointer hover sample so a
        // touch-opened panel has no parked cursor keeping it open.
        if from_touch {
            self.last_pointer = None;
        }
        match self.hit(row, config, x, y) {
            Some(name) => vec![RouteEvent::PressOpen {
                name,
                from_touch,
                origin: if from_touch {
                    PanelOrigin::Touch
                } else {
                    PanelOrigin::Pointer
                },
            }],
            None => Vec::new(),
        }
    }

    pub fn route_release(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        x: f64,
        y: f64,
        source: InputSource,
        now_ms: f64,
    ) -> Vec<RouteEvent> {
        self.now_ms = now_ms;
        if !self.in_bounds(row, config, x, y) {
            return self.force_leave();
        }
        let from_touch = source == InputSource::Touch;
        if from_touch {
            return Vec::new();
        }
        self.last_pointer = Some((x, y));
        let target = self.hit(row, config, x, y);
        self.cancel_enter_open();
        self.pending_open = None;
        let mut events = Vec::new();
        if target == self.hover_target {
            if let Some(name) = target {
                events.push(RouteEvent::Motion(name));
            }
            return events;
        }
        if let Some(old) = self.hover_target.take() {
            events.push(RouteEvent::Leave(old.clone()));
            events.push(RouteEvent::HoverLeave(old));
        }
        self.hover_target = target.clone();
        self.pending_open = None;
        self.cancel_enter_open();
        if let Some(name) = target {
            events.push(RouteEvent::HoverEnter(name.clone()));
            events.push(RouteEvent::Motion(name));
        }
        events
    }

    /// Re-evaluate the stationary pointer after move mode restores the row.
    /// Move mode consumes pointer events, leaving the pre-move hover target and
    /// geometry-commit gate latched; a real cursor over an applet reopens it now.
    pub fn rearm_after_move(
        &mut self,
        row: &DockRow,
        config: &DockConfig,
        now_ms: f64,
    ) -> Vec<RouteEvent> {
        self.now_ms = now_ms;
        self.cancel_enter_open();
        self.pending_open = None;
        self.last_in_bounds_motion_ms = now_ms;
        let target = self.last_pointer.and_then(|(x, y)| {
            if self.in_bounds(row, config, x, y) {
                self.hit(row, config, x, y)
            } else {
                None
            }
        });
        let mut events = Vec::new();
        if let Some(old) = self.hover_target.take() {
            events.push(RouteEvent::Leave(old.clone()));
            events.push(RouteEvent::HoverLeave(old));
        }
        self.hover_target = target.clone();
        if let Some(name) = target {
            if self.touch_hover_blocked(now_ms) || self.ghosted {
                events.push(RouteEvent::Motion(name));
            } else {
                events.push(RouteEvent::HoverEnter(name.clone()));
                events.push(RouteEvent::Enter(name));
            }
        }
        events
    }

    pub fn pointer_over(&self, row: &DockRow, config: &DockConfig, name: &str) -> bool {
        let Some((x, y)) = self.last_pointer else {
            return false;
        };
        self.hit(row, config, x, y).as_deref() == Some(name)
    }

    /// Advance router time and emit a deferred hover open once its guard elapsed.
    pub fn tick(&mut self, _row: &DockRow, _config: &DockConfig, now_ms: f64) -> Vec<RouteEvent> {
        self.now_ms = now_ms;
        let Some(pending) = self.enter_open.clone() else {
            return Vec::new();
        };
        if now_ms + 1e-6 < pending.deadline_ms {
            return Vec::new();
        }
        self.enter_open = None;
        if self.hover_target.as_deref() == Some(pending.target.as_str())
            && !self.touch_hover_blocked(now_ms)
        {
            let _ = (pending.x, pending.y);
            vec![RouteEvent::Enter(pending.target)]
        } else {
            Vec::new()
        }
    }

    /// Record window focus state.
    pub fn route_focus(&mut self, focused: bool, now_ms: f64) -> Vec<RouteEvent> {
        self.now_ms = now_ms;
        self.focused = focused;
        Vec::new()
    }

    pub fn next_deadline_ms(&self) -> Option<f64> {
        self.enter_open.as_ref().map(|pending| pending.deadline_ms)
    }

    pub fn route_state_debug(&self, row: &DockRow, config: &DockConfig) -> String {
        let panels: Vec<String> = row
            .entries()
            .iter()
            .filter(|entry| entry.panel_open && !entry.hidden)
            .map(|entry| {
                format!(
                    "{{\"name\":\"{}\",\"slot\":{},\"oh\":{},\"regionOh\":{}}}",
                    entry.name,
                    (entry.slot - self.band_start).round(),
                    entry.panel_oh.round(),
                    entry.region_oh.round()
                )
            })
            .collect();
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for entry in row.entries().iter().filter(|entry| !entry.hidden) {
            let slot = entry.slot - self.band_start;
            min = min.min(slot);
            max = max.max(slot + config.layout.icon_size);
        }
        let (bd_start, bd_end) = if min.is_finite() {
            (min.round() as i64, max.round() as i64)
        } else {
            (0, 0)
        };
        format!(
            "surface active={} hover={} bd=[{},{}] bandLen={} bandApplied=[{},{}] panels=[{}]",
            self.hover_target.is_some(),
            self.hover_target.as_deref().unwrap_or("null"),
            bd_start,
            bd_end,
            self.band_len.round(),
            self.band_applied_start.round(),
            self.band_applied_len.round(),
            panels.join(",")
        )
    }
}

fn compute_band(row: &DockRow, icon_size: f64) -> Option<(f64, f64)> {
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    for entry in row.entries() {
        if entry.hidden {
            continue;
        }
        if entry.slot < start {
            start = entry.slot;
        }
        if entry.slot + icon_size > end {
            end = entry.slot + icon_size;
        }
    }
    if end <= start {
        None
    } else {
        Some((start, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;
    use crate::layout::dock_geometry;
    use crate::row::DockRow;
    use crate::state::OverflowMode;

    fn row_fixture() -> (DockConfig, DockRow, SurfaceRouter) {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config.clone(),
            vec!["volume".into(), "wifi".into(), "workspaces".into()],
            "bottom-middle",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let axes = CaptureAxes::from_geometry(row.geometry());
        let mut router = SurfaceRouter::new(axes);
        router.attach(&row, &config, 0.0);
        (config, row, router)
    }

    fn oriented_row(position: &str) -> (DockConfig, DockRow, SurfaceRouter) {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config.clone(),
            vec!["volume".into(), "wifi".into(), "workspaces".into()],
            position,
            OverflowMode::Show,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let axes = CaptureAxes::from_geometry(row.geometry());
        let mut router = SurfaceRouter::new(axes);
        router.attach(&row, &config, 0.0);
        (config, row, router)
    }

    fn row_grow_point(row: &DockRow, row_coord: f64, grow_coord: f64) -> (f64, f64) {
        match row.geometry().row_axis {
            Axis::X => (row_coord, grow_coord),
            Axis::Y => (grow_coord, row_coord),
        }
    }

    fn visible_slots(row: &DockRow, router: &SurfaceRouter) -> Vec<(String, f64)> {
        let mut slots: Vec<(String, f64)> = row
            .entries()
            .iter()
            .filter(|entry| !entry.hidden && !entry.suppressed && entry.appear > 0.001)
            .map(|entry| (entry.name.clone(), entry.slot - router.band_start))
            .collect();
        slots.sort_by(|a, b| a.1.total_cmp(&b.1));
        slots
    }

    fn flush_for(row: &DockRow, config: &DockConfig) -> f64 {
        if row.geometry().grow_dir < 0 {
            config.layout.pill_height - config.layout.icon_size
        } else {
            0.0
        }
    }

    #[test]
    fn panel_hub_is_single_open_and_reports_origin() {
        let mut hub = PanelHub::new();
        assert!(!hub.is_open());
        assert_eq!(hub.open_panel("wifi", PanelOrigin::Pointer), None);
        assert_eq!(hub.current(), Some("wifi"));
        assert_eq!(
            hub.open_panel("volume", PanelOrigin::Touch),
            Some("wifi".to_string())
        );
        assert_eq!(hub.origin(), Some(PanelOrigin::Touch));
        assert_eq!(hub.close_open_panel(), Some("volume".to_string()));
        assert!(!hub.is_open());
    }

    #[test]
    fn auto_close_delay_prefers_tablet_and_arms_only_when_needed() {
        let spans = AutoCloseSpans {
            tablet_ms: 3000.0,
            touch_ms: 5000.0,
        };
        assert_eq!(auto_close_delay(PanelOrigin::Pointer, false, spans), None);
        assert_eq!(
            auto_close_delay(PanelOrigin::Pointer, true, spans),
            Some(3000.0)
        );
        assert_eq!(
            auto_close_delay(PanelOrigin::Touch, false, spans),
            Some(5000.0)
        );
        assert_eq!(
            auto_close_delay(PanelOrigin::Touch, true, spans),
            Some(3000.0)
        );
    }

    #[test]
    fn panel_auto_close_fires_rearms_on_guards_and_restarts_on_touch() {
        let mut policy = PanelAutoClose::new(3000.0, 5000.0);
        policy.set_panel_state(true, PanelOrigin::Touch, 0.0);
        assert_eq!(policy.timer_delay_ms(), Some(5000.0));
        assert!(!policy.tick(4999.0));
        assert!(policy.tick(5000.0));
        assert_eq!(policy.fired(), 1);
        assert_eq!(policy.timer_delay_ms(), Some(5000.0));
        policy.set_tablet(true, 5100.0);
        assert_eq!(policy.timer_delay_ms(), Some(3000.0));
        assert!(policy.note_touch_interaction(6000.0));
        assert!(!policy.tick(8500.0));
        assert!(policy.tick(9000.0));
        policy.set_panel_state(false, PanelOrigin::Touch, 9100.0);
        assert_eq!(policy.timer_delay_ms(), None);
        assert!(policy.info().contains("panelCloseFired=2"));
    }

    #[test]
    fn touch_hold_suspends_auto_close_until_release() {
        let mut policy = PanelAutoClose::new(3000.0, 5000.0);
        policy.set_panel_state(true, PanelOrigin::Touch, 0.0);
        assert_eq!(policy.deadline_ms(), Some(5000.0));
        policy.set_touch_held(true, 100.0);
        assert!(policy.touch_held());
        assert_eq!(policy.deadline_ms(), None);
        assert_eq!(policy.timer_delay_ms(), Some(5000.0));
        assert!(!policy.tick(6000.0));
        assert_eq!(policy.fired(), 0);
        policy.set_touch_held(false, 6100.0);
        assert!(!policy.touch_held());
        assert_eq!(policy.deadline_ms(), Some(11_100.0));
        assert!(!policy.tick(11_099.0));
        assert!(policy.tick(11_100.0));
        assert_eq!(policy.fired(), 1);
    }

    #[test]
    fn touch_devices_classify_emulated_pointer_events_as_touch() {
        let mut devices = TouchDevices::new();
        assert_eq!(
            devices.classify(Some(7), InputSource::Pointer, false),
            InputSource::Pointer
        );
        assert_eq!(
            devices.classify(Some(3), InputSource::Pointer, true),
            InputSource::Touch
        );
        assert!(devices.is_screen_device(3));
        assert_eq!(
            devices.classify(Some(3), InputSource::Pointer, false),
            InputSource::Touch
        );
        assert_eq!(
            devices.classify(Some(7), InputSource::Pointer, false),
            InputSource::Pointer
        );
    }

    #[test]
    fn circular_applet_hit_rejects_square_corners_and_gaps() {
        let (config, row, router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let cx = slot + icon_size / 2.0;
        let cy = config.layout.pill_height - icon_size / 2.0;
        let corner = (slot + 2.0, cy - icon_size / 2.0 + 2.0);

        let (captured, hit) = router.capture_at(&row, &config, cx, cy);
        assert!(captured);
        assert_eq!(hit.as_deref(), Some("wifi"));
        let (captured_corner, hit_corner) = router.capture_at(&row, &config, corner.0, corner.1);
        assert!(!captured_corner);
        assert_eq!(hit_corner, None);
        let gap_x = row.entry("volume").unwrap().slot - router.band_start + icon_size + 3.0;
        let (captured_gap, hit_gap) = router.capture_at(&row, &config, gap_x, cy);
        assert!(!captured_gap);
        assert_eq!(hit_gap, None);

        let region = router.capture_region(&row, &config);
        let input = region.input_region();
        assert!(!region.contains(corner.0, corner.1));
        assert!(!input.contains(corner.0.floor() as i32, corner.1.floor() as i32));
        assert!(input.contains(cx.floor() as i32, cy.floor() as i32));
    }

    #[test]
    fn pill_input_region_absorbs_gap_corners_across_orientations() {
        for position in ["bottom-middle", "top-middle", "left-middle", "right-middle"] {
            let (config, row, router) = oriented_row(position);
            let icon = config.layout.icon_size;
            let pill = config.layout.pill_height;
            let radius = icon / 2.0;
            let flush = flush_for(&row, &config);
            let input = router.input_region(&row, &config);
            let total = router.band_len;
            let mid_lo = radius.ceil() as i32;
            let mid_hi = (total - radius).floor() as i32;
            for row_i in mid_lo..mid_hi {
                for grow_i in (flush.round() as i32)..((flush + icon).round() as i32) {
                    let (x, y) = row_grow_point(&row, row_i as f64, grow_i as f64);
                    assert!(
                        input.contains(x as i32, y as i32),
                        "{position}: strip pixel {x},{y} outside input region"
                    );
                }
            }
            let cy = flush + radius;
            for row_coord in [1.0, 3.0, radius, total - radius, total - 3.0, total - 1.0] {
                let (x, y) = row_grow_point(&row, row_coord, cy);
                assert!(
                    input.contains(x as i32, y as i32),
                    "{position}: cap pixel {x},{y} outside input region"
                );
            }
            for offset in [-4.0, 4.0] {
                let (x, y) = row_grow_point(&row, 3.0, cy + offset);
                assert!(
                    input.contains(x as i32, y as i32),
                    "{position}: cap interior {x},{y} outside input region"
                );
            }
            let (x, y) = row_grow_point(&row, 2.0, flush + 2.0);
            assert!(
                !input.contains(x as i32, y as i32),
                "{position}: square cap corner {x},{y} must stay click-through"
            );
            let (x, y) = row_grow_point(
                &row,
                total / 2.0,
                if row.geometry().grow_dir < 0 {
                    4.0
                } else {
                    pill - 4.0
                },
            );
            assert!(
                !input.contains(x as i32, y as i32),
                "{position}: backdrop outside strip {x},{y} must stay click-through"
            );
        }
    }

    #[test]
    fn route_enter_leaves_previous_hover_target() {
        let (config, row, mut router) = row_fixture();
        let icon = config.layout.icon_size;
        let flush = flush_for(&row, &config);
        let slots = visible_slots(&row, &router);
        let target = slots
            .iter()
            .find(|(name, _)| name == "workspaces")
            .expect("workspaces slot")
            .1;
        let (x, y) = row_grow_point(&row, target + icon / 2.0, flush + icon / 2.0);
        router.hover_target = Some("wifi".to_string());
        let events = router.route_enter(&row, &config, x, y, InputSource::Pointer, 300.0);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, RouteEvent::Leave(name) if name == "wifi")),
            "old hover must emit Leave: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, RouteEvent::HoverLeave(name) if name == "wifi")),
            "old hover must emit HoverLeave: {events:?}"
        );
        assert_eq!(router.hover_target.as_deref(), Some("workspaces"));
    }

    #[test]
    fn pointer_from_square_corners_and_gaps_opens_disc_immediately() {
        for position in ["bottom-middle", "top-middle", "left-middle", "right-middle"] {
            let (config, row, mut router) = oriented_row(position);
            let icon = config.layout.icon_size;
            let radius = icon / 2.0;
            let flush = flush_for(&row, &config);
            let slots = visible_slots(&row, &router);
            let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
            let next_slot = slots
                .iter()
                .find(|(name, _)| name == "workspaces")
                .unwrap()
                .1;
            let center = row_grow_point(&row, wifi_slot + radius, flush + radius);
            let mut now = 100.0;
            for (dr, dg) in [
                (2.0, 2.0),
                (icon - 2.0, 2.0),
                (2.0, icon - 2.0),
                (icon - 2.0, icon - 2.0),
            ] {
                router.route_leave(InputSource::Pointer, now);
                now += 1.0;
                let corner = row_grow_point(&row, wifi_slot + dr, flush + dg);
                assert_eq!(router.hit(&row, &config, corner.0, corner.1), None);
                let enter = router.route_enter(
                    &row,
                    &config,
                    corner.0,
                    corner.1,
                    InputSource::Pointer,
                    now,
                );
                assert!(
                    enter.is_empty(),
                    "{position} corner {dr},{dg} enter should be a no-op: {enter:?}"
                );
                now += 10.0;
                let motion = router.route_motion(
                    &row,
                    &config,
                    center.0,
                    center.1,
                    InputSource::Pointer,
                    now,
                );
                assert!(
                    motion.contains(&RouteEvent::Enter("wifi".into())),
                    "{position} corner {dr},{dg} to disc did not open: {motion:?}"
                );
                now += 10.0;
                router.route_leave(InputSource::Pointer, now);
                now += 10.0;
                let corner_motion = router.route_motion(
                    &row,
                    &config,
                    corner.0,
                    corner.1,
                    InputSource::Pointer,
                    now,
                );
                assert!(
                    corner_motion.iter().all(|event| matches!(
                        event,
                        RouteEvent::Leave(_) | RouteEvent::HoverLeave(_)
                    )),
                    "{position} corner motion should stay no-op: {corner_motion:?}"
                );
                now += 10.0;
                let motion = router.route_motion(
                    &row,
                    &config,
                    center.0,
                    center.1,
                    InputSource::Pointer,
                    now,
                );
                assert!(
                    motion.contains(&RouteEvent::Enter("wifi".into())),
                    "{position} corner motion {dr},{dg} to disc did not open: {motion:?}"
                );
                now += 10.0;
            }
            let gap_x = wifi_slot + icon + (next_slot - (wifi_slot + icon)) / 2.0;
            let gap = row_grow_point(&row, gap_x, flush + radius);
            assert_eq!(router.hit(&row, &config, gap.0, gap.1), None);
            router.route_leave(InputSource::Pointer, now);
            now += 10.0;
            let _ = router.route_enter(&row, &config, gap.0, gap.1, InputSource::Pointer, now);
            now += 10.0;
            let neighbor = row_grow_point(&row, next_slot + radius, flush + radius);
            let crossed = router.route_motion(
                &row,
                &config,
                neighbor.0,
                neighbor.1,
                InputSource::Pointer,
                now,
            );
            assert!(
                crossed.contains(&RouteEvent::Enter("workspaces".into())),
                "{position} gap to neighbor disc did not open: {crossed:?}"
            );
        }
    }

    #[test]
    fn pointer_crossing_disc_edge_within_half_pixel_arms_hover_timer() {
        let (config, row, mut router) = row_fixture();
        let icon = config.layout.icon_size;
        let flush = flush_for(&row, &config);
        let slots = visible_slots(&row, &router);
        let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
        let mut pair = None;
        'scan: for dy in 1..icon as i32 {
            for dx in 1..icon as i32 {
                let row_coord = wifi_slot + dx as f64;
                let grow = flush + dy as f64;
                let inside = row_grow_point(&row, row_coord, grow);
                let outside = row_grow_point(&row, row_coord - 0.2, grow);
                if router.hit(&row, &config, inside.0, inside.1) == Some("wifi".to_string())
                    && router.hit(&row, &config, outside.0, outside.1).is_none()
                {
                    pair = Some((inside, outside));
                    break 'scan;
                }
            }
        }
        let (inside, outside) = pair.expect("disc edge pixel pair");
        assert!((inside.0 - outside.0).abs() < 0.5 && (inside.1 - outside.1).abs() < 0.5);
        let entered = router.route_enter(
            &row,
            &config,
            outside.0,
            outside.1,
            InputSource::Pointer,
            300.0,
        );
        assert!(entered.is_empty());
        assert_eq!(router.hover_target, None);
        let motion = router.route_motion(
            &row,
            &config,
            inside.0,
            inside.1,
            InputSource::Pointer,
            310.0,
        );
        assert!(
            !motion
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_))),
            "sub-half-pixel edge crossing must wait for the enter timer: {motion:?}"
        );
        assert_eq!(router.next_deadline_ms(), Some(370.0));
        let opened = router.tick(&row, &config, 370.0);
        assert_eq!(opened, vec![RouteEvent::Enter("wifi".into())]);
        assert!(router.next_deadline_ms().is_none());
    }

    #[test]
    fn motion_inside_same_applet_rearms_hover_after_panel_close_cycles() {
        let (config, mut row, mut router) = row_fixture();
        let icon = config.layout.icon_size;
        let flush = flush_for(&row, &config);
        let slots = visible_slots(&row, &router);
        let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
        let (x, y) = row_grow_point(&row, wifi_slot + icon / 2.0, flush + icon / 2.0);
        let mut now = 300.0;
        router.route_enter(&row, &config, x, y, InputSource::Pointer, now);
        now += 60.0;
        assert_eq!(
            router.tick(&row, &config, now),
            vec![RouteEvent::Enter("wifi".into())]
        );
        for cycle in 0..4 {
            row.set_panel_open("wifi", true);
            let inside =
                router.route_motion(&row, &config, x + 1.0, y, InputSource::Pointer, now + 10.0);
            assert!(
                !inside
                    .iter()
                    .any(|event| matches!(event, RouteEvent::Enter(_))),
                "open panel cycle {cycle} must not re-enter"
            );
            now += 20.0;
            row.set_panel_open("wifi", false);
            let motion = router.route_motion(&row, &config, x + 2.0, y, InputSource::Pointer, now);
            assert!(
                !motion
                    .iter()
                    .any(|event| matches!(event, RouteEvent::Enter(_)))
            );
            let deadline = router
                .next_deadline_ms()
                .unwrap_or_else(|| panic!("cycle {cycle}: hover timer not armed"));
            assert!(
                (deadline - (now + ENTER_OPEN_DELAY_MS)).abs() < 1e-6,
                "cycle {cycle}: deadline {deadline}, motion now {now}"
            );
            let opened = router.tick(&row, &config, deadline);
            assert_eq!(
                opened,
                vec![RouteEvent::Enter("wifi".into())],
                "cycle {cycle}: motion inside after close did not reopen"
            );
            row.set_panel_open("wifi", true);
            now = deadline + 10.0;
            router.route_motion(&row, &config, x + 3.0, y, InputSource::Pointer, now);
            now += 10.0;
        }
    }

    #[test]
    fn motion_reopens_after_press_release_outside_and_hover_clear_cycles() {
        let (config, row, mut router) = row_fixture();
        let icon = config.layout.icon_size;
        let flush = flush_for(&row, &config);
        let slots = visible_slots(&row, &router);
        let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
        let (x, y) = row_grow_point(&row, wifi_slot + icon / 2.0, flush + icon / 2.0);
        let mut now = 400.0;
        for cycle in 0..4 {
            router.route_leave(InputSource::Pointer, now);
            now += 300.0;
            router.route_enter(&row, &config, x, y, InputSource::Pointer, now);
            now += 60.0;
            assert_eq!(
                router.tick(&row, &config, now),
                vec![RouteEvent::Enter("wifi".into())],
                "cycle {cycle}: initial enter"
            );
            let press = router.route_press(&row, &config, x, y, InputSource::Pointer, now + 5.0);
            assert!(press.iter().any(|event| matches!(
                event,
                RouteEvent::PressOpen { name, .. } if name == "wifi"
            )));
            let release =
                router.route_release(&row, &config, -10.0, y, InputSource::Pointer, now + 10.0);
            assert!(
                !release
                    .iter()
                    .any(|event| matches!(event, RouteEvent::Enter(_))),
                "cycle {cycle}: release must never open"
            );
            assert!(router.hover_target.is_none());
            assert!(router.last_pointer.is_none());
            now += 20.0;
            let motion = router.route_motion(&row, &config, x + 1.0, y, InputSource::Pointer, now);
            assert!(
                motion.contains(&RouteEvent::Enter("wifi".into())),
                "cycle {cycle}: motion after press/release outside did not reopen: {motion:?}"
            );
            now += 10.0;
            router.clear_hover_target();
            let motion = router.route_motion(&row, &config, x + 2.0, y, InputSource::Pointer, now);
            assert!(
                motion.contains(&RouteEvent::Enter("wifi".into())),
                "cycle {cycle}: motion after menu/hover clear did not reopen: {motion:?}"
            );
            now += 10.0;
        }
    }

    #[test]
    fn pointer_and_touch_cross_gap_corners_as_no_ops() {
        for position in ["bottom-middle", "top-middle", "left-middle", "right-middle"] {
            let (config, row, mut router) = oriented_row(position);
            let icon = config.layout.icon_size;
            let radius = icon / 2.0;
            let flush = flush_for(&row, &config);
            let slots = visible_slots(&row, &router);
            let input = router.input_region(&row, &config);
            let mut now = 10.0;
            for pair in slots.windows(2) {
                let gap_start = (pair[0].1 + icon).ceil() as i32;
                let gap_end = pair[1].1.floor() as i32;
                assert!(
                    gap_end > gap_start,
                    "{position}: missing gap between {pair:?}"
                );
                for grow_coord in [
                    flush,
                    flush + 1.0,
                    flush + radius,
                    flush + icon - 2.0,
                    flush + icon - 1.0,
                ] {
                    for row_i in gap_start..gap_end {
                        let (x, y) = row_grow_point(&row, row_i as f64, grow_coord);
                        let (xi, yi) = (x.floor() as i32, y.floor() as i32);
                        assert!(
                            input.contains(xi, yi),
                            "{position}: gap pixel {x},{y} outside input region"
                        );
                        assert_eq!(router.hit(&row, &config, x, y), None);
                        assert_eq!(router.capture_at(&row, &config, x, y), (false, None));
                        assert!(
                            router
                                .route_enter(&row, &config, x, y, InputSource::Pointer, now)
                                .is_empty()
                        );
                        now += 1.0;
                        assert!(router.hover_target.is_none());
                        assert!(
                            router
                                .route_press(&row, &config, x, y, InputSource::Pointer, now)
                                .is_empty()
                        );
                        now += 1.0;
                        assert!(
                            router
                                .route_press(&row, &config, x, y, InputSource::Touch, now)
                                .is_empty()
                        );
                        now += 1.0;
                        for source in [InputSource::Pointer, InputSource::Touch] {
                            let events = router.route_motion(&row, &config, x, y, source, now);
                            assert!(
                                events.iter().all(|event| matches!(
                                    event,
                                    RouteEvent::Leave(_) | RouteEvent::HoverLeave(_)
                                )),
                                "{position}: gap motion at {x},{y} emitted {events:?}"
                            );
                            now += 1.0;
                        }
                    }
                }
            }
            let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
            for (dr, dg) in [
                (2.0, 2.0),
                (icon - 2.0, 2.0),
                (2.0, icon - 2.0),
                (icon - 2.0, icon - 2.0),
            ] {
                let (x, y) = row_grow_point(&row, wifi_slot + dr, flush + dg);
                assert!(input.contains(x as i32, y as i32));
                assert_eq!(router.hit(&row, &config, x, y), None);
                assert!(
                    router
                        .route_enter(&row, &config, x, y, InputSource::Pointer, now)
                        .is_empty()
                );
                now += 1.0;
                assert!(
                    router
                        .route_press(&row, &config, x, y, InputSource::Pointer, now)
                        .is_empty()
                );
                now += 1.0;
                assert!(
                    router
                        .route_press(&row, &config, x, y, InputSource::Touch, now)
                        .is_empty()
                );
                now += 1.0;
                let events = router.route_motion(&row, &config, x, y, InputSource::Touch, now);
                assert!(
                    events.iter().all(|event| matches!(
                        event,
                        RouteEvent::Leave(_) | RouteEvent::HoverLeave(_)
                    )),
                    "{position}: disc corner motion at {x},{y} emitted {events:?}"
                );
                now += 1.0;
            }
            let mid_lo = radius.ceil() as i32;
            let mid_hi = (router.band_len - radius).floor() as i32;
            for row_i in mid_lo..mid_hi {
                for grow_coord in [flush + 1.0, flush + icon - 1.0] {
                    let (x, y) = row_grow_point(&row, row_i as f64, grow_coord);
                    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
                    assert!(
                        input.contains(xi, yi),
                        "{position}: edge path pixel {x},{y} outside input region"
                    );
                    if router.hit(&row, &config, x, y).is_none() {
                        assert!(
                            router
                                .route_enter(&row, &config, x, y, InputSource::Pointer, now)
                                .is_empty()
                        );
                        now += 1.0;
                        assert!(
                            router
                                .route_press(&row, &config, x, y, InputSource::Pointer, now)
                                .is_empty()
                        );
                        now += 1.0;
                        assert!(
                            router
                                .route_press(&row, &config, x, y, InputSource::Touch, now)
                                .is_empty()
                        );
                        now += 1.0;
                    }
                }
            }
            for row_i in 0..(router.band_len.floor() as i32) {
                let (x, y) = row_grow_point(&row, row_i as f64, flush + radius);
                assert!(
                    input.contains(x.floor() as i32, y.floor() as i32),
                    "{position}: centreline pixel {x},{y} outside input region"
                );
            }
        }
    }

    #[test]
    fn open_panel_stadium_and_neighbor_gap_absorb_without_hits() {
        for position in ["bottom-middle", "left-middle"] {
            let (config, mut row, mut router) = oriented_row(position);
            let icon = config.layout.icon_size;
            let pill = config.layout.pill_height;
            let radius = icon / 2.0;
            let flush = flush_for(&row, &config);
            let slots = visible_slots(&row, &router);
            let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
            row.set_panel_open("wifi", true);
            row.set_panel_oh("wifi", pill);
            router.recompute_band(&row, &config, 100.0);
            let input = router.input_region(&row, &config);
            let (x, y) = row_grow_point(&row, wifi_slot + radius, pill / 2.0);
            assert!(input.contains(x as i32, y as i32));
            assert_eq!(router.hit(&row, &config, x, y).as_deref(), Some("wifi"));
            let next_slot = slots
                .iter()
                .find(|(name, _)| name == "workspaces")
                .unwrap()
                .1;
            let gap_row = (wifi_slot + icon + next_slot) / 2.0;
            let (gx, gy) = row_grow_point(&row, gap_row, pill / 2.0);
            assert!(
                !input.contains(gx.floor() as i32, gy.floor() as i32),
                "{position}: panel backdrop outside the strip must stay click-through"
            );
            for grow_coord in [flush, flush + radius, flush + icon - 1.0] {
                let (gx, gy) = row_grow_point(&row, gap_row, grow_coord);
                assert!(input.contains(gx.floor() as i32, gy.floor() as i32));
                assert_eq!(router.hit(&row, &config, gx, gy), None);
                assert!(
                    router
                        .route_enter(&row, &config, gx, gy, InputSource::Pointer, 190.0)
                        .is_empty()
                );
                assert!(router.hover_target.is_none());
                assert!(
                    router
                        .route_press(&row, &config, gx, gy, InputSource::Pointer, 200.0)
                        .is_empty()
                );
                assert!(
                    router
                        .route_press(&row, &config, gx, gy, InputSource::Touch, 210.0)
                        .is_empty()
                );
                for source in [InputSource::Pointer, InputSource::Touch] {
                    let events = router.route_motion(&row, &config, gx, gy, source, 220.0);
                    assert!(events.iter().all(|event| matches!(
                        event,
                        RouteEvent::Leave(_) | RouteEvent::HoverLeave(_)
                    )));
                }
            }
            let (cx, cy) = row_grow_point(&row, next_slot + 2.0, flush + 2.0);
            assert!(input.contains(cx as i32, cy as i32));
            assert_eq!(router.hit(&row, &config, cx, cy), None);
            let far_grow = if row.geometry().grow_dir < 0 {
                2.0
            } else {
                pill - 2.0
            };
            let (px, py) = row_grow_point(&row, wifi_slot + 2.0, far_grow);
            assert!(!input.contains(px as i32, py as i32));
            assert_eq!(router.hit(&row, &config, px, py), None);
        }
    }

    #[test]
    fn suppressed_and_hidden_slots_are_absorbed_no_ops() {
        let (config, mut row, mut router) = oriented_row("bottom-middle");
        let icon = config.layout.icon_size;
        let radius = icon / 2.0;
        let flush = flush_for(&row, &config);
        let slots = visible_slots(&row, &router);
        let wifi_slot = slots.iter().find(|(name, _)| name == "wifi").unwrap().1;
        row.entry_mut("wifi").unwrap().suppressed = true;
        row.entry_mut("wifi").unwrap().appear = 0.5;
        let input = router.input_region(&row, &config);
        for (dr, dg) in [
            (radius, radius),
            (2.0, 2.0),
            (icon - 2.0, 2.0),
            (2.0, icon - 2.0),
            (icon - 2.0, icon - 2.0),
        ] {
            let (x, y) = row_grow_point(&row, wifi_slot + dr, flush + dg);
            assert!(input.contains(x as i32, y as i32));
            assert_eq!(router.hit(&row, &config, x, y), None);
            assert_eq!(router.capture_at(&row, &config, x, y), (false, None));
            assert!(
                router
                    .route_enter(&row, &config, x, y, InputSource::Pointer, 10.0)
                    .is_empty()
            );
            assert!(
                router
                    .route_press(&row, &config, x, y, InputSource::Pointer, 20.0)
                    .is_empty()
            );
            assert!(
                router
                    .route_press(&row, &config, x, y, InputSource::Touch, 30.0)
                    .is_empty()
            );
        }
        let workspaces_slot = slots
            .iter()
            .find(|(name, _)| name == "workspaces")
            .unwrap()
            .1;
        row.entry_mut("workspaces").unwrap().hidden = true;
        row.entry_mut("workspaces").unwrap().appear = 0.0;
        let input = router.input_region(&row, &config);
        let (x, y) = row_grow_point(&row, workspaces_slot + radius, flush + radius);
        assert!(input.contains(x as i32, y as i32));
        assert_eq!(router.hit(&row, &config, x, y), None);
        assert!(
            router
                .route_press(&row, &config, x, y, InputSource::Pointer, 40.0)
                .is_empty()
        );
        assert!(
            router
                .route_press(&row, &config, x, y, InputSource::Touch, 50.0)
                .is_empty()
        );
    }

    #[test]
    fn circular_hit_governs_hover_press_release_and_touch() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let cx = slot + icon_size / 2.0;
        let cy = config.layout.pill_height - icon_size / 2.0;
        let corner = (slot + 2.0, cy - icon_size / 2.0 + 2.0);

        assert!(
            router
                .route_enter(
                    &row,
                    &config,
                    corner.0,
                    corner.1,
                    InputSource::Pointer,
                    10.0
                )
                .is_empty()
        );
        assert!(router.hover_target.is_none());
        assert!(
            router
                .route_press(&row, &config, corner.0, corner.1, InputSource::Touch, 20.0)
                .is_empty()
        );
        let entered = router.route_enter(&row, &config, cx, cy, InputSource::Pointer, 3_000.0);
        assert!(entered.contains(&RouteEvent::HoverEnter("wifi".into())));
        let released = router.route_release(
            &row,
            &config,
            corner.0,
            corner.1,
            InputSource::Pointer,
            3_010.0,
        );
        assert!(
            released
                .iter()
                .any(|event| matches!(event, RouteEvent::Leave(name) if name == "wifi"))
        );
        assert!(
            !released
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
    }

    #[test]
    fn open_panel_and_visible_only_entries_shape_hit_geometry() {
        let (config, mut row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let cx = slot + icon_size / 2.0;
        row.set_panel_open("wifi", true);
        row.set_panel_oh("wifi", 100.0);
        router.recompute_band(&row, &config, 100.0);
        let (captured, hit) = router.capture_at(&row, &config, cx, 45.0);
        assert!(captured);
        assert_eq!(hit.as_deref(), Some("wifi"));
        let (captured_corner, hit_corner) = router.capture_at(&row, &config, slot + 0.5, 40.5);
        assert!(!captured_corner);
        assert_eq!(hit_corner, None);
        row.detach_panel("wifi");

        let cy = config.layout.pill_height - icon_size / 2.0;
        row.entry_mut("wifi").unwrap().appear = 0.0;
        assert_eq!(router.hit(&row, &config, cx, cy), None);
        let (captured_hidden, hit_hidden) = router.capture_at(&row, &config, cx, cy);
        assert!(!captured_hidden);
        assert_eq!(hit_hidden, None);
    }

    #[test]
    fn pointer_hover_defers_open_by_sixty_ms_and_press_cancels_it() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        let events = router.route_enter(&row, &config, x, y, InputSource::Pointer, 300.0);
        assert!(events.contains(&RouteEvent::HoverEnter("wifi".into())));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
        assert_eq!(router.next_deadline_ms(), Some(360.0));
        assert!(router.tick(&row, &config, 359.0).is_empty());
        let opened = router.tick(&row, &config, 360.0);
        assert_eq!(opened, vec![RouteEvent::Enter("wifi".into())]);
        assert!(router.next_deadline_ms().is_none());

        let events = router.route_enter(&row, &config, x, y, InputSource::Pointer, 400.0);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
        let press = router.route_press(&row, &config, x, y, InputSource::Pointer, 410.0);
        assert_eq!(
            press,
            vec![RouteEvent::PressOpen {
                name: "wifi".into(),
                from_touch: false,
                origin: PanelOrigin::Pointer
            }]
        );
        assert!(router.tick(&row, &config, 600.0).is_empty());
        assert!(router.next_deadline_ms().is_none());
    }

    #[test]
    fn hover_enter_cancels_on_leave_and_target_change() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        router.route_enter(&row, &config, x, y, InputSource::Pointer, 300.0);
        assert!(router.next_deadline_ms().is_some());
        router.route_leave(InputSource::Pointer, 310.0);
        assert!(router.tick(&row, &config, 400.0).is_empty());
        assert!(router.next_deadline_ms().is_none());

        router.route_enter(&row, &config, x, y, InputSource::Pointer, 500.0);
        let other = row.entry("workspaces").unwrap().slot - router.band_start;
        let next_x = other + icon_size / 2.0;
        let crossed = router.route_motion(&row, &config, next_x, y, InputSource::Pointer, 520.0);
        assert!(crossed.contains(&RouteEvent::Enter("workspaces".into())));
        assert!(router.next_deadline_ms().is_none());
        assert!(router.tick(&row, &config, 580.0).is_empty());
    }

    #[test]
    fn rapid_motion_crossing_every_applet_emits_enter_immediately() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let y = config.layout.pill_height - icon_size / 2.0;
        let names = ["volume", "wifi", "workspaces"];
        let band_start = router.band_start;
        let xs: Vec<f64> = names
            .iter()
            .map(|name| row.entry(name).unwrap().slot - band_start + icon_size / 2.0)
            .collect();
        router.route_enter(&row, &config, xs[0], y, InputSource::Pointer, 100.0);
        let mut entered = Vec::new();
        for (index, _name) in names.iter().enumerate().skip(1) {
            let events = router.route_motion(
                &row,
                &config,
                xs[index],
                y,
                InputSource::Pointer,
                100.0 + index as f64 * 8.0,
            );
            if let Some(RouteEvent::Enter(entered_name)) = events
                .iter()
                .find(|event| matches!(event, RouteEvent::Enter(_)))
            {
                entered.push(entered_name.clone());
            }
            assert!(router.tick(&row, &config, 500.0).is_empty());
        }
        assert_eq!(entered, vec!["wifi".to_string(), "workspaces".to_string()]);
    }

    #[test]
    fn gap_leave_enter_crossing_opens_each_applet_immediately() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let y = config.layout.pill_height - icon_size / 2.0;
        let names = ["wifi", "workspaces"];
        let band_start = router.band_start;
        let x_of = |name: &str| row.entry(name).unwrap().slot - band_start + icon_size / 2.0;

        router.route_enter(
            &row,
            &config,
            x_of(names[0]),
            y,
            InputSource::Pointer,
            100.0,
        );
        for (index, name) in names.iter().enumerate().skip(1) {
            let leave = router.route_leave(InputSource::Pointer, 108.0 + index as f64 * 8.0);
            assert!(
                leave.iter().any(
                    |event| matches!(event, RouteEvent::Leave(old) if old == names[index - 1])
                ),
                "leave before {name}: {leave:?} hover={:?}",
                router.hover_target
            );
            let events = router.route_enter(
                &row,
                &config,
                x_of(name),
                y,
                InputSource::Pointer,
                114.0 + index as f64 * 8.0,
            );
            assert!(events.contains(&RouteEvent::HoverEnter(name.to_string())));
            assert!(events.contains(&RouteEvent::Enter(name.to_string())));
            assert!(router.next_deadline_ms().is_none());
        }

        router.route_leave(InputSource::Pointer, 1_000.0);
        let bare = router.route_enter(
            &row,
            &config,
            x_of(names[1]),
            y,
            InputSource::Pointer,
            2_000.0,
        );
        assert!(
            !bare
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
        assert_eq!(router.next_deadline_ms(), Some(2_060.0));
    }

    #[test]
    fn move_rearm_opens_applet_under_stationary_cursor_and_touch_stays_blocked() {
        let (config, mut row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let y = config.layout.pill_height - icon_size / 2.0;
        let x = row.entry("wifi").unwrap().slot - router.band_start + icon_size / 2.0;
        router.route_enter(&row, &config, x, y, InputSource::Pointer, 10.0);
        router.tick(&row, &config, 100.0);
        row.enter_move_mode(200.0);
        router.collapse_to_slot(&row, &config, "overflow", 200.0);
        row.exit_move_mode();
        router.set_band_frozen(false);
        router.settle_band(&row, &config, 300.0);
        let events = router.rearm_after_move(&row, &config, 300.0);
        assert!(events.contains(&RouteEvent::Enter("wifi".into())));
        assert!(router.next_deadline_ms().is_none());

        router.note_touch_press(400.0);
        let blocked = router.rearm_after_move(&row, &config, 400.0);
        assert!(
            !blocked
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
        router.clear_touch_press();
    }

    #[test]
    fn touch_first_tap_press_before_deferred_enter_never_opens() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        router.route_enter(&row, &config, x, y, InputSource::Pointer, 300.0);
        assert!(router.next_deadline_ms().is_some());
        let press = router.route_press(&row, &config, x, y, InputSource::Touch, 310.0);
        assert_eq!(
            press,
            vec![RouteEvent::PressOpen {
                name: "wifi".into(),
                from_touch: true,
                origin: PanelOrigin::Touch
            }]
        );
        let events = router.tick(&row, &config, 400.0);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, RouteEvent::Enter(_)))
        );
        assert!(router.next_deadline_ms().is_none());
    }

    #[test]
    fn touch_press_opens_with_touch_origin_and_does_not_write_cursor() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        let enter = router.route_enter(&row, &config, x, y, InputSource::Touch, 10.0);
        assert!(
            !enter
                .iter()
                .any(|e| matches!(e, RouteEvent::HoverEnter(_) | RouteEvent::Enter(_)))
        );
        assert!(router.last_pointer.is_none());
        let press = router.route_press(&row, &config, x, y, InputSource::Touch, 20.0);
        assert_eq!(
            press,
            vec![RouteEvent::PressOpen {
                name: "wifi".into(),
                from_touch: true,
                origin: PanelOrigin::Touch
            }]
        );
        assert!(router.last_pointer.is_none());
        assert!(!router.pointer_over(&row, &config, "wifi"));
        assert!(router.route_leave(InputSource::Touch, 30.0).is_empty());
    }

    #[test]
    fn touch_release_leaves_no_parked_pointer_hover_or_cursor() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        let press = router.route_press(&row, &config, x, y, InputSource::Touch, 20.0);
        assert!(press.iter().any(|event| matches!(
            event,
            RouteEvent::PressOpen {
                from_touch: true,
                ..
            }
        )));
        let release = router.route_release(&row, &config, x, y, InputSource::Touch, 30.0);
        assert!(release.is_empty(), "touch release emitted {release:?}");
        assert!(router.last_pointer.is_none());
        assert!(router.hover_target.is_none());
    }

    #[test]
    fn touch_motion_never_latches_hover_or_cursor() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        let press = router.route_press(&row, &config, x, y, InputSource::Touch, 20.0);
        assert!(press.iter().any(|event| matches!(
            event,
            RouteEvent::PressOpen {
                from_touch: true,
                ..
            }
        )));
        let motion = router.route_motion(&row, &config, x + 3.0, y, InputSource::Touch, 25.0);
        assert!(
            motion.is_empty(),
            "touch motion emitted route events: {motion:?}"
        );
        assert!(router.hover_target.is_none());
        assert!(router.last_pointer.is_none());
    }

    #[test]
    fn release_outside_replays_leave_and_never_opens() {
        let (config, row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        router.route_enter(&row, &config, x, y, InputSource::Pointer, 100.0);
        router.tick(&row, &config, 200.0);
        let events = router.route_release(&row, &config, x, 20.0, InputSource::Pointer, 220.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RouteEvent::Leave(n) if n == "wifi"))
        );
        assert!(!events.iter().any(|e| matches!(e, RouteEvent::Enter(_))));
        let _ = y;
    }

    #[test]
    fn panel_region_uses_latched_region_height_and_grows_with_oh() {
        let (config, mut row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        row.set_panel_open("wifi", true);
        row.set_panel_oh("wifi", 100.0);
        router.recompute_band(&row, &config, 100.0);
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let region = router.capture_region(&row, &config);
        assert!(region.contains(x, 45.0));
        row.set_panel_oh("wifi", 40.0);
        let region = router.capture_region(&row, &config);
        assert!(region.contains(x, 45.0));
        assert_eq!(row.entry("wifi").unwrap().region_oh, 100.0);
        row.detach_panel("wifi");
        assert_eq!(row.entry("wifi").unwrap().region_oh, icon_size);
    }

    #[test]
    fn settle_shrinks_band_and_rechecks_stationary_pointer() {
        let (config, mut row, mut router) = row_fixture();
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        router.route_enter(&row, &config, x, y, InputSource::Pointer, 100.0);
        row.set_applet_hidden("wifi", true);
        row.initial_layout();
        router.recompute_band(&row, &config, 110.0);
        let events = router.settle_band(&row, &config, 120.0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RouteEvent::Leave(n) if n == "wifi"))
        );
    }

    #[test]
    fn move_mode_collapse_freezes_band() {
        let (config, mut row, mut router) = row_fixture();
        row.enter_move_mode(0.0);
        router.collapse_to_slot(&row, &config, "overflow", 0.0);
        assert!(router.band_frozen);
        assert_eq!(router.band_len, config.layout.icon_size);
        let events = router.settle_band(&row, &config, 100.0);
        assert!(events.is_empty());
        row.exit_move_mode();
        router.set_band_frozen(false);
        router.settle_band(&row, &config, 200.0);
        assert!(router.band_len > config.layout.icon_size);
    }

    #[test]
    fn geometry_axes_route_vertical_docks_on_y_axis() {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config.clone(),
            vec!["wifi".into()],
            "left-middle",
            OverflowMode::Show,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let geometry = dock_geometry("left-middle", &config.layout);
        assert_eq!(geometry.row_axis, Axis::Y);
        let mut router = SurfaceRouter::new(CaptureAxes::from_geometry(&geometry));
        router.attach(&row, &config, 0.0);
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = icon_size / 2.0;
        let y = slot + icon_size / 2.0;
        let (captured, hit) = router.capture_at(&row, &config, x, y);
        assert!(captured);
        assert_eq!(hit.as_deref(), Some("wifi"));
    }

    #[test]
    fn ghosted_surface_captures_nothing() {
        let (config, row, mut router) = row_fixture();
        router.set_ghosted(true, 0.0);
        let icon_size = config.layout.icon_size;
        let slot = row.entry("wifi").unwrap().slot - router.band_start;
        let x = slot + icon_size / 2.0;
        let y = config.layout.pill_height - icon_size / 2.0;
        let (captured, hit) = router.capture_at(&row, &config, x, y);
        assert!(!captured);
        assert_eq!(hit, None);
    }
}
