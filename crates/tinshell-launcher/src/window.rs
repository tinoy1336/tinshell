//! Launcher window model: query state, selection, scrolling, input and
//! deterministic Cairo/Pango rendering.

use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::geometry::Size;
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::text::{TextAlign, draw_text, style_text};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextInput, UiStyle};

use crate::bang_token::{path_bang_argument, splice_bang_token};
use crate::combiner::{Combiner, ResultBatch, SourceContext};
use crate::config;
use crate::insert::TargetInfo;
use crate::path_util::{PathAutofill, is_path_shaped};
use crate::row_caps::{CAP_PX_DESC, CAP_PX_TITLE, cap_chars, description_lines};
use crate::scroll::{
    ROW_PITCH_FALLBACK_PX, ScrollDecision, ScrollUnit, clamp_offset, offset_for_selection,
    scroll_decision, step_selection, viewport_pixels, viewport_rows,
};
use crate::sources::emoji::{EMOJI_ROW_PITCH, emoji_grid_height, emoji_scroll_top};
use crate::text_tools::parse_colour;
use crate::types::{LauncherRow, RowAction, RowCategory};

const CARD_PADDING: f64 = 6.0;
const ENTRY_HEIGHT: f64 = 34.0;
const ROW_RADIUS: f64 = 12.0;
const PANEL_RADIUS: f64 = 14.0;
const ROW_GAP: f64 = 6.0;
const ROW_CONTENT_HEIGHT: f64 = 38.0;
const PREVIEW_CONTENT_HEIGHT: f64 = 90.0;
const DESC_LINE_HEIGHT: f64 = 15.0;
const ROW_ICON_SIZE: f64 = 16.0;
const ROW_SPACING: f64 = 10.0;
const ROW_PAD_X: f64 = 12.0;
const ROW_PAD_Y: f64 = 6.0;
const EMOJI_CELL_HEIGHT: f64 = 42.0;
const EMOJI_GAP: f64 = 4.0;
const CARD_RADIUS: f64 = PANEL_RADIUS;

/// Card height animation duration in milliseconds.
pub const HEIGHT_ANIM_MS: u64 = 180;
/// Wheel scroll easing duration in milliseconds.
pub const SCROLL_ANIM_MS: u64 = 120;
/// Animation frame interval in milliseconds.
pub const FRAME_INTERVAL_MS: u64 = 16;
/// One full spinner revolution in milliseconds.
pub const SPIN_PERIOD_MS: u64 = 2500;

/// Cubic ease-in-out for the card height animation.
pub fn ease_cubic_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Cubic ease-out for wheel scroll animation.
pub fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Card height at animation progress `t` from `from` to `to`.
pub fn animated_height(from: f64, to: f64, t: f64) -> f64 {
    (from + (to - from) * ease_cubic_in_out(t)).round()
}

fn frame_deadline(origin_ms: u64, now_ms: u64, end_ms: u64) -> Option<u64> {
    if now_ms >= end_ms {
        return None;
    }
    if now_ms < origin_ms {
        return Some(origin_ms.min(end_ms));
    }
    let steps = now_ms.saturating_sub(origin_ms) / FRAME_INTERVAL_MS + 1;
    Some(
        origin_ms
            .saturating_add(steps.saturating_mul(FRAME_INTERVAL_MS))
            .min(end_ms),
    )
}

/// Running card height transition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightAnimation {
    pub from: f64,
    pub to: f64,
    pub started_ms: u64,
    pub duration_ms: u64,
}

/// Running wheel scroll transition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollAnimation {
    pub from: f64,
    pub to: f64,
    pub started_ms: u64,
    pub duration_ms: u64,
}

/// Busy spinner phase.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpinMode {
    Stopped,
    Spinning { started_ms: u64, from: f64 },
}

/// Rotating busy spinner state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpinnerState {
    mode: SpinMode,
    angle: f64,
}

impl Default for SpinnerState {
    fn default() -> Self {
        Self::new()
    }
}

impl SpinnerState {
    pub fn new() -> Self {
        Self {
            mode: SpinMode::Stopped,
            angle: 0.0,
        }
    }

    pub fn angle(&self) -> f64 {
        self.angle
    }

    pub fn mode(&self) -> SpinMode {
        self.mode
    }

    pub fn reset(&mut self) {
        self.mode = SpinMode::Stopped;
        self.angle = 0.0;
    }

    /// Advance the phase for one clock tick with the current busy flag.
    pub fn advance(&mut self, active: bool, now_ms: u64) -> bool {
        let tau = std::f64::consts::TAU;
        match self.mode {
            SpinMode::Stopped => {
                if active {
                    self.mode = SpinMode::Spinning {
                        started_ms: now_ms,
                        from: self.angle,
                    };
                    true
                } else {
                    false
                }
            }
            SpinMode::Spinning { started_ms, from } => {
                if active {
                    self.angle = from
                        + (now_ms.saturating_sub(started_ms) as f64 / SPIN_PERIOD_MS as f64) * tau;
                    true
                } else {
                    self.angle = 0.0;
                    self.mode = SpinMode::Stopped;
                    true
                }
            }
        }
    }

    /// Next spinner frame or stop deadline in monotonic milliseconds.
    pub fn next_deadline_ms(&self, now_ms: u64, active: bool) -> Option<u64> {
        match (active, self.mode) {
            (true, SpinMode::Spinning { .. }) => Some(now_ms.saturating_add(FRAME_INTERVAL_MS)),
            (true, SpinMode::Stopped) => Some(now_ms),
            (false, SpinMode::Spinning { .. }) => Some(now_ms),
            (false, SpinMode::Stopped) => None,
        }
    }
}

/// One activation result for the host to execute.
#[derive(Debug, Clone, PartialEq)]
pub struct Activation {
    pub action: RowAction,
    pub hide: bool,
    pub selected: usize,
    pub count: usize,
    pub ran: bool,
}

/// Keyboard outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyOutcome {
    Handled,
    Unhandled,
    Hide,
    Activate(Activation),
}

/// Positioned row in the card layout.
#[derive(Debug, Clone, PartialEq)]
pub struct RowSlot {
    pub index: usize,
    pub rect: Rect,
    pub block_top: f64,
    pub block_height: f64,
    pub prime_rect: Option<Rect>,
    pub emoji_cells: Vec<(usize, Rect)>,
    pub grid_rect: Option<Rect>,
    pub grid_viewport: Option<Rect>,
}

/// Complete card geometry for one render pass.
#[derive(Debug, Clone, PartialEq)]
pub struct LauncherLayout {
    pub surface: Size,
    pub card: Rect,
    pub entry_row: Rect,
    pub entry_icon: Rect,
    pub entry_text: Rect,
    pub entry_cursor: Rect,
    pub spinner: Rect,
    pub list: Rect,
    pub list_content_height: f64,
    pub list_viewport_height: f64,
    pub row_pitch: f64,
    pub rows: Vec<RowSlot>,
}

impl LauncherLayout {
    pub fn card_height(&self) -> f64 {
        self.card.height
    }

    pub fn list_offset_px(&self, offset: f64) -> f64 {
        offset * self.row_pitch
    }
}

fn row_executes(action: &RowAction) -> bool {
    matches!(
        action,
        RowAction::Copy(_)
            | RowAction::Open(_)
            | RowAction::Launch { .. }
            | RowAction::Spawn(_)
            | RowAction::CreateOpen { .. }
    )
}

/// Calculator, unit, currency and approved lookup bangs settle into history
/// without Enter; shapes and search/action bangs require explicit activation.
fn row_auto_commits(row: &LauncherRow) -> bool {
    if row.category == RowCategory::Calc {
        return !row.id.starts_with("shape:");
    }
    if row.category != RowCategory::Bang {
        return false;
    }
    matches!(
        row.id.as_str(),
        "bang:b64"
            | "bang:b64d"
            | "bang:enc"
            | "bang:dec"
            | "bang:json"
            | "bang:rgb"
            | "bang:cron"
            | "bang:jwt"
            | "bang:epoch"
            | "bang:sha"
            | "bang:md5"
            | "bang:uuid"
            | "bang:wc"
            | "bang:cc"
    ) || row.id.starts_with("bang:port:")
        || row.id.starts_with("bang:!def:")
        || row.id.starts_with("bang:!tr:")
}

fn rows_settle_history(rows: &[LauncherRow]) -> bool {
    rows.iter().any(|row| {
        row_auto_commits(row)
            && (row_executes(&row.action) || matches!(row.action, RowAction::Preview))
    })
}

struct RecentCommitSnapshot {
    query: String,
    input_text: String,
    cursor: usize,
    selection: Option<(usize, usize)>,
    selection_start: Option<usize>,
    selection_end: Option<usize>,
    results: Vec<LauncherRow>,
    selected: usize,
    noninteractive_deadline_ms: Option<u64>,
}

/// Launcher window state.
pub struct LauncherWindow {
    pub visible: bool,
    pub input: TextInput,
    pub combiner: Combiner,
    pub results: Vec<LauncherRow>,
    pub selected: usize,
    pub scroll_offset: f64,
    pub scroll_target: Option<f64>,
    pub scroll_anim: Option<ScrollAnimation>,
    pub flick_list: tinshell_ui::scroll::FlickScroll,
    pub flick_list_px: f64,
    pub flick_emoji: tinshell_ui::scroll::FlickScroll,
    pub flick_emoji_px: f64,
    pub height: f64,
    pub height_initialized: bool,
    pub height_anim: Option<HeightAnimation>,
    pub spinner: SpinnerState,
    pub anim_clock_ms: u64,
    pub emoji_selected: usize,
    pub emoji_scroll_row: usize,
    pub pending_glyphs: Vec<String>,
    recent_commit_snapshot: Option<RecentCommitSnapshot>,
    pub history: Vec<String>,
    pub target_before: Option<TargetInfo>,
    pub busy: bool,
    pub shift_held: bool,
    pub ctrl_held: bool,
    pub autofill: PathAutofill,
    pub selection_start: Option<usize>,
    pub selection_end: Option<usize>,
    pub hovered_row: Option<usize>,
    pub hovered_prime: Option<usize>,
    pub hovered_emoji: Option<usize>,
    pub focused: bool,
    pub text_dragging: bool,
    pub show_cursor: bool,
    pub pending_insertion: Option<String>,
    pub pending_records: Vec<String>,
    pub last_activation: Option<Activation>,
    pub pending_history: Vec<String>,
    provisional_history: Option<String>,
    noninteractive_deadline_ms: Option<u64>,
    suppress_noninteractive_hide: bool,
    last_click: Option<(usize, std::time::Instant)>,
    card_width_override: Option<f64>,
    cursor_blink_origin_ms: u64,
    /// Captured launcher fixtures keep the v1 glyph painting including its
    /// uncapped colour-emoji bitmap strike; live windows cap the glyph size.
    pub v1_reference_glyphs: bool,
}

impl Default for LauncherWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl LauncherWindow {
    pub fn new() -> Self {
        Self {
            visible: false,
            input: TextInput::new(),
            combiner: Combiner::new(),
            results: Vec::new(),
            selected: 0,
            scroll_offset: 0.0,
            scroll_target: None,
            scroll_anim: None,
            flick_list: tinshell_ui::scroll::FlickScroll::new(),
            flick_list_px: 0.0,
            flick_emoji: tinshell_ui::scroll::FlickScroll::new(),
            flick_emoji_px: 0.0,
            height: 0.0,
            height_initialized: false,
            height_anim: None,
            spinner: SpinnerState::new(),
            anim_clock_ms: 0,
            emoji_selected: 0,
            emoji_scroll_row: 0,
            pending_glyphs: Vec::new(),
            recent_commit_snapshot: None,
            history: Vec::new(),
            target_before: None,
            busy: false,
            shift_held: false,
            ctrl_held: false,
            autofill: PathAutofill::new(std::path::PathBuf::from("/")),
            selection_start: None,
            selection_end: None,
            hovered_row: None,
            hovered_prime: None,
            hovered_emoji: None,
            focused: true,
            text_dragging: false,
            show_cursor: true,
            pending_insertion: None,
            pending_records: Vec::new(),
            last_activation: None,
            pending_history: Vec::new(),
            provisional_history: None,
            noninteractive_deadline_ms: None,
            suppress_noninteractive_hide: false,
            last_click: None,
            card_width_override: None,
            cursor_blink_origin_ms: 0,
            v1_reference_glyphs: false,
        }
    }

    pub fn with_card_width(mut self, width: f64) -> Self {
        self.card_width_override = Some(width);
        self
    }

    pub fn set_card_width(&mut self, width: f64) {
        self.card_width_override = Some(width);
    }

    pub fn card_width_hint(&self) -> Option<f64> {
        self.card_width_override
    }

    /// Reset caret blink phase to visible at `now_ms`.
    pub fn reset_cursor_blink(&mut self, now_ms: u64) {
        self.cursor_blink_origin_ms = now_ms;
    }

    pub fn cursor_blink_opacity(&self) -> f64 {
        if !(self.focused && self.show_cursor) || self.entry_selection().is_some() {
            return 0.0;
        }
        tinshell_draw::caret::blink_alpha(self.anim_clock_ms, self.cursor_blink_origin_ms)
    }

    pub fn cursor_blink_visible(&self) -> bool {
        self.cursor_blink_opacity() > 0.0
    }

    pub fn entry_selection(&self) -> Option<(usize, usize)> {
        self.input
            .selection()
            .or_else(|| self.selection_range_chars())
    }

    pub fn show(&mut self, ctx: &SourceContext<'_>) {
        self.provisional_history = None;
        self.noninteractive_deadline_ms = None;
        self.suppress_noninteractive_hide = false;
        self.input.set_text("");
        self.selected = 0;
        self.results.clear();
        self.scroll_offset = 0.0;
        self.scroll_target = None;
        self.scroll_anim = None;
        self.height = 0.0;
        self.height_initialized = false;
        self.height_anim = None;
        self.spinner.reset();
        self.busy = false;
        self.emoji_selected = 0;
        self.emoji_scroll_row = 0;
        self.pending_glyphs.clear();
        self.recent_commit_snapshot = None;
        self.pending_insertion = None;
        self.pending_records.clear();
        self.selection_start = None;
        self.selection_end = None;
        self.text_dragging = false;
        self.shift_held = false;
        self.ctrl_held = false;
        self.focused = true;
        self.show_cursor = true;
        self.cursor_blink_origin_ms = self.anim_clock_ms;
        if self.combiner.is_emoji_mode() {
            self.combiner.set_emoji_mode(false, ctx);
        }
        let batch = self.combiner.query_did_change("", ctx);
        self.apply_batch(batch, ctx.config);
        self.last_click = None;
        self.visible = true;
    }

    pub fn hide(&mut self) {
        if self.visible
            && !self.suppress_noninteractive_hide
            && !self.busy
            && self.combiner.pending_work().is_none()
        {
            let query = self.input.text().trim().to_string();
            if !query.is_empty()
                && self.combiner.query().trim() == query
                && rows_settle_history(&self.results)
            {
                self.record_noninteractive_history(&query);
            }
        }
        self.provisional_history = None;
        self.recent_commit_snapshot = None;
        self.noninteractive_deadline_ms = None;
        self.suppress_noninteractive_hide = false;
        self.visible = false;
        self.focused = false;
        self.show_cursor = false;
        self.last_click = None;
        self.shift_held = false;
        self.ctrl_held = false;
        self.combiner.cancel();
        self.busy = false;
        self.spinner.reset();
        self.scroll_anim = None;
        self.scroll_target = None;
        self.height_anim = None;
        self.height_initialized = false;
        self.height = 0.0;
        self.pending_glyphs.clear();
        self.selection_start = None;
        self.selection_end = None;
        self.text_dragging = false;
        self.target_before = None;
    }

    pub fn toggle(&mut self, ctx: &SourceContext<'_>) -> bool {
        if self.visible {
            self.hide();
            false
        } else {
            self.show(ctx);
            true
        }
    }

    /// The emoji keybind contract: closed opens in emoji mode, open in emoji
    /// mode closes, open in another mode switches to emoji mode.
    pub fn emoji_mode(&mut self, ctx: &SourceContext<'_>) {
        if !self.visible {
            self.show(ctx);
            if let Some(batch) = self.combiner.set_emoji_mode(true, ctx) {
                self.apply_batch(batch, ctx.config);
            }
            return;
        }
        if self.combiner.is_emoji_mode() {
            self.hide();
        } else if let Some(batch) = self.combiner.set_emoji_mode(true, ctx) {
            self.apply_batch(batch, ctx.config);
        }
    }

    pub fn set_query(&mut self, text: &str, ctx: &SourceContext<'_>) {
        self.input.set_text(text);
        self.autofill.reset();
        self.selection_start = None;
        self.selection_end = None;
        let batch = self.combiner.query_did_change(text, ctx);
        self.apply_batch(batch, ctx.config);
    }

    pub fn apply_batch(&mut self, batch: ResultBatch, store: &ConfigStore) {
        let previous = self.selected;
        let fresh = !batch.incremental;
        let emoji_mode = batch.emoji_mode;
        self.results = batch.results;
        let mut next = if batch.incremental { previous } else { 0 };
        if next >= self.results.len() {
            next = self.results.len().saturating_sub(1);
        }
        if batch.emoji_mode
            && !self.results.is_empty()
            && !self.results[self.results.len() - 1]
                .emoji_entries
                .is_empty()
        {
            next = self.results.len() - 1;
        }
        self.selected = next;
        if fresh {
            self.emoji_selected = 0;
            self.emoji_scroll_row = 0;
        }
        self.follow_selection_with_config(store);
        self.retarget_height(store);
        if fresh {
            let query = self.input.text().trim().to_string();
            let settles = rows_settle_history(&self.results);
            if !self.visible || emoji_mode || query.is_empty() || !settles {
                self.noninteractive_deadline_ms = None;
            } else {
                self.suppress_noninteractive_hide = false;
                let settle = crate::config::calc_debounce_ms(store).max(1);
                self.noninteractive_deadline_ms = Some(self.anim_clock_ms.saturating_add(settle));
            }
        }
    }

    pub fn emoji_row_index(&self) -> Option<usize> {
        self.results
            .last()
            .and_then(|row| (!row.emoji_entries.is_empty()).then(|| self.results.len() - 1))
    }

    pub fn emoji_grid_active(&self) -> bool {
        self.emoji_row_index() == Some(self.selected)
    }

    pub fn emoji_grid_rows(&self, store: &ConfigStore) -> usize {
        let Some(index) = self.emoji_row_index() else {
            return 0;
        };
        let columns = config::emoji_columns(store).max(1);
        self.results[index].emoji_entries.len().div_ceil(columns)
    }

    pub fn move_selection(&mut self, delta: i32, store: &ConfigStore) {
        if self.results.is_empty() {
            return;
        }
        let len = self.results.len() as i64;
        self.selected = (((self.selected as i64 + delta as i64) % len + len) % len) as usize;
        self.follow_selection_with_config(store);
    }

    pub fn move_emoji_selection(&mut self, delta: i32, store: &ConfigStore) {
        let Some(index) = self.emoji_row_index() else {
            return;
        };
        let len = self.results[index].emoji_entries.len();
        if len == 0 {
            return;
        }
        let len_i = len as i64;
        self.emoji_selected =
            (((self.emoji_selected as i64 + delta as i64) % len_i + len_i) % len_i) as usize;
        self.sync_emoji_scroll(store);
    }

    pub fn sync_emoji_scroll(&mut self, store: &ConfigStore) {
        let Some(index) = self.emoji_row_index() else {
            return;
        };
        let total = self.results[index].emoji_entries.len();
        self.emoji_scroll_row = emoji_scroll_top(
            self.emoji_selected,
            total,
            config::emoji_columns(store),
            config::emoji_visible_rows(store),
            self.emoji_scroll_row,
        );
    }

    fn list_pitch(&self, store: &ConfigStore) -> f64 {
        let Some(first) = self.results.first() else {
            return ROW_PITCH_FALLBACK_PX;
        };
        self.block_height(first, store)
    }

    fn viewport_row_count(&self, store: &ConfigStore) -> usize {
        viewport_rows(config::list_height(store), self.results.len())
    }

    fn viewport_height(&self, store: &ConfigStore) -> f64 {
        let pitch = self.list_pitch(store);
        viewport_pixels(config::list_height(store), pitch)
    }

    pub fn follow_selection_with_config(&mut self, store: &ConfigStore) {
        if self.results.is_empty() {
            return;
        }
        let viewport = self.viewport_row_count(store);
        let base = self.scroll_target.unwrap_or(self.scroll_offset);
        let target = offset_for_selection(self.selected, base, viewport, self.results.len());
        self.scroll_target = Some(target);
        self.scroll_offset = target;
        self.scroll_anim = None;
    }

    fn follow_selection_animated(&mut self, store: &ConfigStore) {
        if self.results.is_empty() {
            return;
        }
        let viewport = self.viewport_row_count(store);
        let base = self.scroll_target.unwrap_or(self.scroll_offset);
        let target = offset_for_selection(self.selected, base, viewport, self.results.len());
        self.scroll_target = Some(target);
        let now = self.anim_clock_ms;
        let from = self.scroll_position_at(now);
        self.scroll_offset = from;
        if (target - from).abs() < 0.001 {
            self.scroll_offset = target;
            self.scroll_anim = None;
            return;
        }
        self.scroll_anim = Some(ScrollAnimation {
            from,
            to: target,
            started_ms: now,
            duration_ms: SCROLL_ANIM_MS,
        });
    }

    fn scroll_position_at(&self, now_ms: u64) -> f64 {
        let Some(anim) = self.scroll_anim else {
            return self.scroll_offset;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            return anim.to;
        }
        let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
        anim.from + (anim.to - anim.from) * ease_out_cubic(t)
    }

    fn advance_scroll(&mut self, now_ms: u64) {
        let Some(anim) = self.scroll_anim else {
            return;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            self.scroll_offset = anim.to;
            self.scroll_anim = None;
        } else {
            let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
            self.scroll_offset = anim.from + (anim.to - anim.from) * ease_out_cubic(t);
        }
    }

    fn current_height_at(&self, now_ms: u64) -> f64 {
        let Some(anim) = self.height_anim else {
            return self.height;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            return anim.to;
        }
        let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
        animated_height(anim.from, anim.to, t)
    }

    fn retarget_height(&mut self, store: &ConfigStore) {
        let width = self
            .card_width_hint()
            .unwrap_or_else(|| config::card_width(store, 1280.0));
        self.retarget_height_for_width(store, width);
    }

    /// Retarget the animated card height for a known outer card width.
    pub(crate) fn retarget_height_for_width(&mut self, store: &ConfigStore, width: f64) {
        let target = crate::v1_render::target_height_for_width(self, store, width);
        let now = self.anim_clock_ms;
        if !self.height_initialized || self.height <= 0.0 {
            self.height = target;
            self.height_initialized = true;
            self.height_anim = None;
            return;
        }
        let current = self.current_height_at(now);
        if self
            .height_anim
            .as_ref()
            .is_some_and(|anim| (anim.to - target).abs() < 0.5)
        {
            self.height = current;
            return;
        }
        if (target - current).abs() < 1.0 {
            self.height = target;
            self.height_anim = None;
            return;
        }
        self.height = current;
        self.height_anim = Some(HeightAnimation {
            from: current,
            to: target,
            started_ms: now,
            duration_ms: HEIGHT_ANIM_MS,
        });
    }

    fn advance_height(&mut self, now_ms: u64) {
        let Some(anim) = self.height_anim else {
            return;
        };
        let elapsed = now_ms.saturating_sub(anim.started_ms);
        if elapsed >= anim.duration_ms {
            self.height = anim.to;
            self.height_anim = None;
        } else {
            let t = elapsed as f64 / anim.duration_ms.max(1) as f64;
            self.height = animated_height(anim.from, anim.to, t);
        }
    }

    /// Current animated card height for the live layer surface.
    pub fn current_height(&self) -> f64 {
        self.height
    }

    /// Fingerprint of every visible field that can change a painted frame.
    pub fn visual_fingerprint(&self, store: &ConfigStore) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.visible.hash(&mut hasher);
        self.focused.hash(&mut hasher);
        self.show_cursor.hash(&mut hasher);
        self.busy.hash(&mut hasher);
        self.ctrl_held.hash(&mut hasher);
        self.v1_reference_glyphs.hash(&mut hasher);
        self.input.text().hash(&mut hasher);
        self.input.cursor().hash(&mut hasher);
        self.entry_selection().hash(&mut hasher);
        self.selected.hash(&mut hasher);
        self.emoji_selected.hash(&mut hasher);
        self.emoji_scroll_row.hash(&mut hasher);
        self.hovered_row.hash(&mut hasher);
        self.hovered_prime.hash(&mut hasher);
        self.hovered_emoji.hash(&mut hasher);
        self.scroll_offset.to_bits().hash(&mut hasher);
        self.spinner_angle().to_bits().hash(&mut hasher);
        self.cursor_blink_opacity().to_bits().hash(&mut hasher);
        self.pending_glyphs.hash(&mut hasher);
        self.results.len().hash(&mut hasher);
        for row in &self.results {
            row.title.hash(&mut hasher);
            row.description.hash(&mut hasher);
            row.icon.hash(&mut hasher);
            row.preview.hash(&mut hasher);
            row.run_prime.is_some().hash(&mut hasher);
            row.emoji_entries.len().hash(&mut hasher);
            for entry in &row.emoji_entries {
                entry.glyph.hash(&mut hasher);
            }
        }
        config::hover_colour(store).hash(&mut hasher);
        config::selection_colour(store).hash(&mut hasher);
        config::accent_colour(store).hash(&mut hasher);
        config::list_height(store).hash(&mut hasher);
        config::emoji_columns(store).hash(&mut hasher);
        config::emoji_visible_rows(store).hash(&mut hasher);
        config::emoji_glyph_size(store).to_bits().hash(&mut hasher);
        hasher.finish()
    }

    /// Current spinner rotation in radians.
    pub fn spinner_angle(&self) -> f64 {
        self.spinner.angle()
    }

    /// Advance all frame-driven window animations to `now_ms`.
    pub fn tick(&mut self, now_ms: u64) {
        self.anim_clock_ms = now_ms;
        self.advance_height(now_ms);
        self.advance_scroll(now_ms);
        self.spinner.advance(self.busy, now_ms);
        if let Some(deadline) = self.noninteractive_deadline_ms
            && now_ms >= deadline
        {
            self.noninteractive_deadline_ms = None;
            if self.visible && !self.busy {
                let query = self.input.text().trim().to_string();
                if !query.is_empty()
                    && self.combiner.query().trim() == query
                    && rows_settle_history(&self.results)
                {
                    self.record_noninteractive_history(&query);
                }
            }
        }
    }

    /// Earliest animation deadline in monotonic milliseconds.
    pub fn next_animation_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.visible {
            return None;
        }
        let mut next: Option<u64> = None;
        let mut merge = |deadline: Option<u64>| {
            if let Some(deadline) = deadline {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        };
        merge(self.height_anim.and_then(|anim| {
            frame_deadline(
                anim.started_ms,
                now_ms,
                anim.started_ms.saturating_add(anim.duration_ms),
            )
        }));
        merge(self.scroll_anim.and_then(|anim| {
            frame_deadline(
                anim.started_ms,
                now_ms,
                anim.started_ms.saturating_add(anim.duration_ms),
            )
        }));
        merge(
            self.flick_list
                .next_deadline_ms(now_ms as f64, 60.0)
                .map(|deadline| deadline.ceil().max(now_ms as f64) as u64),
        );
        merge(
            self.flick_emoji
                .next_deadline_ms(now_ms as f64, 60.0)
                .map(|deadline| deadline.ceil().max(now_ms as f64) as u64),
        );
        merge(self.spinner.next_deadline_ms(now_ms, self.busy));
        merge(self.noninteractive_deadline_ms);
        if self.focused && self.show_cursor && self.entry_selection().is_none() {
            merge(tinshell_draw::caret::next_deadline(
                now_ms,
                self.cursor_blink_origin_ms,
            ));
        }
        next
    }

    pub fn emoji_grid_rows_for(&self, store: &ConfigStore) -> usize {
        self.emoji_grid_rows(store)
    }

    pub fn apply_list_scroll(&mut self, unit: ScrollUnit, dy: f64, store: &ConfigStore) -> bool {
        let decision = scroll_decision(unit, dy, self.emoji_grid_active());
        match decision {
            ScrollDecision::Ignore => true,
            ScrollDecision::Continuous => false,
            ScrollDecision::Step(steps) => {
                if self.results.is_empty() {
                    return false;
                }
                self.selected = step_selection(self.selected, steps, self.results.len());
                self.follow_selection_animated(store);
                true
            }
        }
    }

    pub fn apply_emoji_scroll(&mut self, unit: ScrollUnit, dy: f64, store: &ConfigStore) -> bool {
        let decision = scroll_decision(unit, dy, false);
        match decision {
            ScrollDecision::Ignore => true,
            ScrollDecision::Continuous => false,
            ScrollDecision::Step(steps) => {
                let rows = self.emoji_grid_rows_for(store);
                let visible = config::emoji_visible_rows(store);
                let next = clamp_offset(self.emoji_scroll_row as f64 + steps as f64, rows, visible);
                self.emoji_scroll_row = next as usize;
                true
            }
        }
    }

    fn block_height(&self, row: &LauncherRow, store: &ConfigStore) -> f64 {
        if !row.emoji_entries.is_empty() {
            let columns = config::emoji_columns(store).max(1);
            let total_rows = row.emoji_entries.len().div_ceil(columns);
            let visible = config::emoji_visible_rows(store);
            let grid_h = total_rows.min(visible) as f64 * EMOJI_ROW_PITCH;
            let pending = if self.pending_glyphs.is_empty() {
                0.0
            } else {
                18.0 + 6.0
            };
            return ROW_GAP + 6.0 + 18.0 + 6.0 + pending + grid_h + 8.0;
        }
        if row.preview {
            ROW_GAP + PREVIEW_CONTENT_HEIGHT
        } else {
            ROW_GAP + ROW_CONTENT_HEIGHT
        }
    }

    fn content_height(&self, store: &ConfigStore) -> f64 {
        self.results
            .iter()
            .map(|row| self.block_height(row, store))
            .sum()
    }

    /// Compute the complete geometry for a surface size.
    pub fn layout(&self, width: f64, height: f64, store: &ConfigStore) -> LauncherLayout {
        crate::v1_render::layout(self, width, height, store)
    }

    #[allow(dead_code)]
    fn legacy_layout(&self, width: f64, height: f64, store: &ConfigStore) -> LauncherLayout {
        let card_width = self
            .card_width_override
            .unwrap_or_else(|| config::card_width(store, width));
        let pitch = self.list_pitch(store);
        let content_height = self.content_height(store);
        let viewport_px = self.viewport_height(store);
        let list_viewport_height = if self.results.is_empty() {
            0.0
        } else {
            content_height.min(viewport_px)
        };
        let card_height = CARD_PADDING * 2.0 + ENTRY_HEIGHT + list_viewport_height;
        let card_x = ((width - card_width) / 2.0).round();
        let card_y = ((height - card_height) / 2.0).round();
        let card = Rect::new(card_x, card_y, card_width, card_height);
        let entry_row = Rect::new(
            card.x + CARD_PADDING,
            card.y + CARD_PADDING,
            card.width - CARD_PADDING * 2.0,
            ENTRY_HEIGHT,
        );
        let entry_icon = Rect::new(
            entry_row.x + ROW_PAD_X,
            entry_row.y + (ENTRY_HEIGHT - 16.0) / 2.0 + 1.0,
            16.0,
            16.0,
        );
        let text_left = entry_icon.x + 16.0 + 14.0;
        let spinner_width = 20.0;
        let entry_text = Rect::new(
            text_left,
            entry_row.y,
            (entry_row.right() - ROW_PAD_X - spinner_width - text_left).max(0.0),
            entry_row.height,
        );
        let cursor_width = 1.5;
        let cursor_x = entry_text.x;
        let entry_cursor = Rect::new(
            cursor_x,
            entry_row.y + (entry_row.height - 20.0) / 2.0,
            cursor_width,
            20.0,
        );
        let spinner = Rect::new(
            entry_row.right() - ROW_PAD_X - 16.0,
            entry_row.y + (ENTRY_HEIGHT - 16.0) / 2.0,
            16.0,
            16.0,
        );
        let list = Rect::new(
            card.x + CARD_PADDING,
            entry_row.bottom(),
            card.width - CARD_PADDING * 2.0,
            list_viewport_height,
        );
        let scroll_px = self.scroll_offset * pitch;
        let mut block_top = -scroll_px;
        let mut rows = Vec::new();
        for (index, row) in self.results.iter().enumerate() {
            let block_height = self.block_height(row, store);
            let rect = if !row.emoji_entries.is_empty() {
                Rect::new(
                    list.x,
                    list.y + block_top + ROW_GAP,
                    list.width,
                    block_height - ROW_GAP,
                )
            } else if row.preview {
                Rect::new(
                    list.x,
                    list.y + block_top + ROW_GAP,
                    list.width,
                    PREVIEW_CONTENT_HEIGHT,
                )
            } else {
                Rect::new(
                    list.x,
                    list.y + block_top + ROW_GAP,
                    list.width,
                    ROW_CONTENT_HEIGHT,
                )
            };
            let mut slot = RowSlot {
                index,
                rect,
                block_top: list.y + block_top,
                block_height,
                prime_rect: None,
                emoji_cells: Vec::new(),
                grid_rect: None,
                grid_viewport: None,
            };
            if row.run_prime.is_some() && row.emoji_entries.is_empty() {
                let button = Rect::new(
                    rect.right() - ROW_PAD_X - 20.0,
                    rect.y + (rect.height - 20.0) / 2.0,
                    20.0,
                    20.0,
                );
                slot.prime_rect = Some(button);
            }
            if !row.emoji_entries.is_empty() {
                let columns = config::emoji_columns(store).max(1);
                let pending_h = if self.pending_glyphs.is_empty() {
                    0.0
                } else {
                    18.0 + 6.0
                };
                let grid_top = rect.y + 6.0 + 18.0 + 6.0 + pending_h;
                let grid_inner_x = rect.x + 8.0;
                let grid_inner_w = (rect.width - 16.0).max(0.0);
                let total_rows = row.emoji_entries.len().div_ceil(columns);
                let visible = config::emoji_visible_rows(store);
                let viewport_h = total_rows.min(visible) as f64 * EMOJI_ROW_PITCH;
                let grid_rect = Rect::new(grid_inner_x, grid_top, grid_inner_w, viewport_h);
                let grid_viewport = grid_rect;
                let cell_w =
                    ((grid_inner_w - EMOJI_GAP * (columns as f64 - 1.0)) / columns as f64).max(0.0);
                let mut cells = Vec::new();
                let first_row = self.emoji_scroll_row;
                for row_index in first_row..(first_row + visible).min(total_rows) {
                    for col in 0..columns {
                        let entry_index = row_index * columns + col;
                        if entry_index >= row.emoji_entries.len() {
                            break;
                        }
                        let cell_x = grid_inner_x + col as f64 * (cell_w + EMOJI_GAP);
                        let cell_y = grid_top + row_index as f64 * EMOJI_ROW_PITCH
                            - first_row as f64 * EMOJI_ROW_PITCH;
                        cells.push((
                            entry_index,
                            Rect::new(cell_x, cell_y, cell_w, EMOJI_CELL_HEIGHT),
                        ));
                    }
                }
                slot.emoji_cells = cells;
                slot.grid_rect = Some(grid_rect);
                slot.grid_viewport = Some(grid_viewport);
            }
            rows.push(slot);
            block_top += block_height;
        }
        LauncherLayout {
            surface: Size::new(width, height),
            card,
            entry_row,
            entry_icon,
            entry_text,
            entry_cursor,
            spinner,
            list,
            list_content_height: content_height,
            list_viewport_height,
            row_pitch: pitch,
            rows,
        }
    }

    pub fn row_pitch(&self, store: &ConfigStore) -> f64 {
        let _ = self.list_pitch(store);
        let width = self
            .card_width_override
            .unwrap_or_else(|| config::card_width(store, 1280.0));
        self.layout(1280.0, 900.0, store)
            .rows
            .first()
            .map(|slot| slot.block_height)
            .unwrap_or_else(|| {
                let _ = width;
                ROW_PITCH_FALLBACK_PX
            })
    }

    /// Render the card into an offscreen ARGB32 surface.
    pub fn render_surface(
        &self,
        target: RenderTarget,
        store: &ConfigStore,
    ) -> Result<cairo::ImageSurface, tinshell_ui::UiError> {
        HeadlessSurface::render(target, |canvas| {
            self.paint(canvas, target.width, target.height, store);
        })
    }

    /// Render the card into an offscreen PNG.
    pub fn render_png(
        &self,
        target: RenderTarget,
        store: &ConfigStore,
    ) -> Result<Vec<u8>, tinshell_ui::UiError> {
        HeadlessSurface::render_png(target, |canvas| {
            self.paint(canvas, target.width, target.height, store);
        })
    }

    fn paint(&self, canvas: &Canvas, width: f64, height: f64, store: &ConfigStore) {
        crate::v1_render::paint(self, canvas, width, height, store);
    }

    #[allow(dead_code)]
    fn legacy_paint(&self, canvas: &Canvas, width: f64, height: f64, store: &ConfigStore) {
        let layout = self.legacy_layout(width, height, store);
        let style = UiStyle::builtin();
        canvas.fill_rounded_rect(layout.card, CornerRadii::uniform(CARD_RADIUS), style.panel);
        self.paint_entry(canvas, &layout, &style, store);
        if layout.list.height > 0.0 {
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(
                layout.list.x,
                layout.list.y,
                layout.list.width,
                layout.list.height,
            );
            cr.clip();
            for slot in &layout.rows {
                if slot.rect.bottom() < layout.list.y || slot.rect.y > layout.list.bottom() {
                    continue;
                }
                self.paint_row(canvas, slot, &style, store);
            }
            let _ = cr.restore();
            self.paint_scrollbars(canvas, &layout, store);
        }
    }

    #[allow(dead_code)]
    fn paint_scrollbars(&self, canvas: &Canvas, layout: &LauncherLayout, store: &ConfigStore) {
        let thumb = Paint::from_rgb8(255, 255, 255, 0.22);
        if layout.list_content_height > layout.list.height + 0.5 {
            let ratio = layout.list.height / layout.list_content_height;
            let thumb_h = (layout.list.height * ratio)
                .max(24.0)
                .min(layout.list.height);
            let range = (layout.list_content_height - layout.list.height).max(1.0);
            let progress = (self.scroll_offset * layout.row_pitch / range).clamp(0.0, 1.0);
            let y = layout.list.y + progress * (layout.list.height - thumb_h);
            canvas.fill_rounded_rect(
                Rect::new(layout.list.right() - 2.0, y, 2.0, thumb_h),
                CornerRadii::uniform(1.0),
                thumb,
            );
        }
        let Some(index) = self.emoji_row_index() else {
            return;
        };
        let Some(slot) = layout.rows.iter().find(|slot| slot.index == index) else {
            return;
        };
        let Some(grid) = slot.grid_viewport else {
            return;
        };
        let total = self.results[index].emoji_entries.len();
        let columns = config::emoji_columns(store).max(1);
        let total_rows = total.div_ceil(columns);
        let visible = config::emoji_visible_rows(store);
        if total_rows <= visible {
            return;
        }
        let thumb_h = (grid.height * visible as f64 / total_rows as f64)
            .max(24.0)
            .min(grid.height);
        let range = (total_rows - visible) as f64;
        let progress = (self.emoji_scroll_row as f64 / range).clamp(0.0, 1.0);
        let y = grid.y + progress * (grid.height - thumb_h);
        canvas.fill_rounded_rect(
            Rect::new(grid.right() - 2.0, y, 2.0, thumb_h),
            CornerRadii::uniform(1.0),
            thumb,
        );
    }

    #[allow(dead_code)]
    fn paint_entry(
        &self,
        canvas: &Canvas,
        layout: &LauncherLayout,
        style: &UiStyle,
        store: &ConfigStore,
    ) {
        canvas.fill_rounded_rect(
            layout.entry_row,
            CornerRadii::uniform(ROW_RADIUS),
            style.hover,
        );
        let icon = if self.input.text().trim_start().starts_with("!py") {
            "\u{e73c}"
        } else {
            "\u{f002}"
        };
        let icon_rgb = style.ink_muted;
        let _ = tinshell_ui::icon::draw_icon(
            canvas,
            layout.entry_icon.x + 8.0,
            layout.entry_icon.y + 8.0,
            icon,
            style,
            16.0,
            icon_rgb,
        );
        let text_style = style_text(style, 16.0, style.ink, TextStyleWeight::Normal);
        let text = self.input.text();
        if let Some((start, end)) = self.selection_range_chars() {
            let prefix: String = text.chars().take(start).collect();
            let selected: String = text.chars().skip(start).take(end - start).collect();
            let metrics = tinshell_ui::text::measure_text(canvas, &prefix, &text_style);
            let sel_style = style_text(style, 16.0, style.ink_emphasis, TextStyleWeight::Normal);
            let sel_metrics = tinshell_ui::text::measure_text(canvas, &selected, &sel_style);
            canvas.fill_rect(
                Rect::new(
                    layout.entry_text.x + metrics.logical_width,
                    layout.entry_text.y + 6.0,
                    sel_metrics.logical_width,
                    layout.entry_text.height - 12.0,
                ),
                style.selected,
            );
            draw_text(
                canvas,
                layout.entry_text,
                text,
                &text_style,
                TextAlign::Left,
            );
        } else {
            draw_text(
                canvas,
                layout.entry_text,
                text,
                &text_style,
                TextAlign::Left,
            );
            if self.focused && self.show_cursor {
                let prefix: String = text.chars().take(self.input.cursor()).collect();
                let metrics = tinshell_ui::text::measure_text(canvas, &prefix, &text_style);
                let cursor_x = layout.entry_text.x + metrics.logical_width + 1.0;
                canvas.fill_rect(
                    Rect::new(
                        cursor_x,
                        layout.entry_cursor.y,
                        layout.entry_cursor.width,
                        layout.entry_cursor.height,
                    ),
                    style.accent,
                );
            }
        }
        if self.busy {
            let angle = self.spinner_angle();
            let cr = canvas.context();
            let rotated = angle.abs() > 0.005;
            if rotated {
                let cx = layout.spinner.x + layout.spinner.width / 2.0;
                let cy = layout.spinner.y + layout.spinner.height / 2.0;
                let _ = cr.save();
                cr.translate(cx, cy);
                cr.rotate(angle);
                cr.translate(-cx, -cy);
            }
            let _ = tinshell_ui::icon::draw_icon(
                canvas,
                layout.spinner.x + 8.0,
                layout.spinner.y + 8.0,
                "\u{f0450}",
                style,
                16.0,
                style.accent,
            );
            if rotated {
                let _ = cr.restore();
            }
        }
        let _ = store;
    }

    fn selection_range_chars(&self) -> Option<(usize, usize)> {
        let start = self.selection_start?;
        let end = self.selection_end?;
        (end > start).then_some((start, end))
    }

    #[allow(dead_code)]
    fn paint_row(&self, canvas: &Canvas, slot: &RowSlot, style: &UiStyle, store: &ConfigStore) {
        let row = &self.results[slot.index];
        let selected = slot.index == self.selected;
        if !row.emoji_entries.is_empty() {
            self.paint_emoji_row(canvas, slot, row, selected, style, store);
            return;
        }
        let background = if selected {
            parse_paint(
                &config::selection_colour(store),
                Paint::new(0.05, 0.1, 0.2, 0.22),
            )
        } else {
            style.hover
        };
        canvas.fill_rounded_rect(slot.rect, CornerRadii::uniform(ROW_RADIUS), background);
        let mut text_rect = Rect::new(
            slot.rect.x + ROW_PAD_X,
            slot.rect.y + ROW_PAD_Y,
            slot.rect.width - ROW_PAD_X * 2.0,
            slot.rect.height - ROW_PAD_Y * 2.0,
        );
        if let Some(icon) = row.icon.as_deref() {
            let icon_colour = if selected {
                style.ink_emphasis
            } else {
                style.ink_muted
            };
            let _ = tinshell_ui::icon::draw_icon(
                canvas,
                text_rect.x + ROW_ICON_SIZE / 2.0,
                slot.rect.y + slot.rect.height / 2.0,
                icon_glyph(icon),
                style,
                ROW_ICON_SIZE,
                icon_colour,
            );
            let offset = ROW_ICON_SIZE + ROW_SPACING;
            text_rect = Rect::new(
                text_rect.x + offset,
                text_rect.y,
                (text_rect.width - offset).max(0.0),
                text_rect.height,
            );
        }
        if let Some(prime_rect) = slot.prime_rect {
            let offset = 20.0 + 4.0;
            text_rect = Rect::new(
                text_rect.x,
                text_rect.y,
                (text_rect.width - offset).max(0.0),
                text_rect.height,
            );
            let green = (selected && self.ctrl_held) || self.hovered_prime == Some(slot.index);
            let colour = if green {
                Paint::from_rgb8(118, 185, 0, 1.0)
            } else {
                Paint::from_rgb8(255, 255, 255, 0.6)
            };
            let _ = tinshell_ui::icon::draw_icon(
                canvas,
                prime_rect.x + prime_rect.width / 2.0,
                prime_rect.y + prime_rect.height / 2.0,
                "\u{f0239}",
                style,
                16.0,
                colour,
            );
        }
        let title_colour = if selected {
            style.ink_emphasis
        } else {
            style.ink_muted
        };
        let title_style = style_text(style, 12.0, title_colour, TextStyleWeight::Normal);
        if row.preview {
            if let Some(description) = row.description.as_deref() {
                let title_rect = Rect::new(text_rect.x, text_rect.y, text_rect.width, 18.0);
                draw_text(
                    canvas,
                    title_rect,
                    &truncate_for_width(&row.title, text_rect.width, CAP_PX_TITLE),
                    &title_style,
                    TextAlign::Left,
                );
                let desc_style = preview_desc_style(style, selected, text_rect.width);
                let _preview_lines = description_lines(true) as f64 * DESC_LINE_HEIGHT;
                let desc_rect = Rect::new(
                    text_rect.x,
                    text_rect.y + 18.0,
                    text_rect.width,
                    text_rect.height - 18.0,
                );
                let cr = canvas.context();
                let _ = cr.save();
                cr.rectangle(desc_rect.x, desc_rect.y, desc_rect.width, desc_rect.height);
                cr.clip();
                let layout = canvas.pango_layout(description, &desc_style);
                canvas.draw_layout(desc_rect.x, desc_rect.y, &layout);
                let _ = cr.restore();
            } else {
                draw_text(canvas, text_rect, &row.title, &title_style, TextAlign::Left);
            }
            return;
        }
        if let Some(description) = row.description.as_deref() {
            let half = text_rect.height / 2.0;
            let title_rect = Rect::new(text_rect.x, text_rect.y, text_rect.width, half);
            let desc_rect = Rect::new(text_rect.x, text_rect.y + half, text_rect.width, half);
            draw_text(
                canvas,
                title_rect,
                &truncate_for_width(&row.title, text_rect.width, CAP_PX_TITLE),
                &title_style,
                TextAlign::Left,
            );
            let desc_colour = if selected {
                Paint::from_rgb8(255, 255, 255, 0.8)
            } else {
                style.ink_faint
            };
            let desc_style = style_text(style, 10.0, desc_colour, TextStyleWeight::Normal);
            draw_text(
                canvas,
                desc_rect,
                &truncate_for_width(description, text_rect.width, CAP_PX_DESC),
                &desc_style,
                TextAlign::Left,
            );
        } else {
            draw_text(
                canvas,
                text_rect,
                &truncate_for_width(&row.title, text_rect.width, CAP_PX_TITLE),
                &title_style,
                TextAlign::Left,
            );
        }
    }

    #[allow(dead_code)]
    fn paint_emoji_row(
        &self,
        canvas: &Canvas,
        slot: &RowSlot,
        row: &LauncherRow,
        selected: bool,
        style: &UiStyle,
        store: &ConfigStore,
    ) {
        let background = if selected {
            parse_paint(
                &config::selection_colour(store),
                Paint::new(0.05, 0.1, 0.2, 0.22),
            )
        } else {
            style.hover
        };
        canvas.fill_rounded_rect(slot.rect, CornerRadii::uniform(ROW_RADIUS), background);
        let title_rect = Rect::new(
            slot.rect.x + 8.0 + 6.0,
            slot.rect.y + 6.0,
            (slot.rect.width - 16.0 - 12.0).max(0.0),
            18.0,
        );
        let accent = parse_paint(&config::accent_colour(store), style.accent);
        let title_style = style_text(style, 12.0, accent, TextStyleWeight::Normal);
        draw_text(
            canvas,
            title_rect,
            &truncate_for_width(&row.title, title_rect.width, CAP_PX_TITLE),
            &title_style,
            TextAlign::Left,
        );
        if !self.pending_glyphs.is_empty() {
            let pending_rect = Rect::new(
                slot.rect.x + 8.0 + 6.0,
                title_rect.bottom() + 6.0,
                (slot.rect.width - 16.0 - 12.0).max(0.0),
                18.0,
            );
            let glyphs = self.pending_glyphs.join("");
            let text = format!("Pending ({}): {glyphs}", self.pending_glyphs.len());
            let pending_style = style_text(
                style,
                12.0,
                Paint::from_rgb8(255, 255, 255, 0.85),
                TextStyleWeight::Normal,
            );
            draw_text(canvas, pending_rect, &text, &pending_style, TextAlign::Left);
        }
        let Some(grid_rect) = slot.grid_rect else {
            return;
        };
        let glyph_size = config::emoji_glyph_size(store);
        let selected_colour = parse_paint(
            &config::selection_colour(store),
            Paint::new(0.05, 0.1, 0.2, 0.22),
        );
        let hover_colour =
            parse_paint(&config::hover_colour(store), Paint::new(1.0, 1.0, 1.0, 0.1));
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(grid_rect.x, grid_rect.y, grid_rect.width, grid_rect.height);
        cr.clip();
        let glyph_style = TextStyle {
            family: style.font_family.clone(),
            size_px: glyph_size,
            colour: style.ink,
            weight: TextStyleWeight::Normal,
            ellipsize: false,
            wrap_width: None,
            letter_spacing: 0.0,
        };
        let grid_active = self.emoji_grid_active();
        for (entry_index, rect) in &slot.emoji_cells {
            let is_selected = grid_active && *entry_index == self.emoji_selected;
            let is_hovered = self.hovered_emoji == Some(*entry_index);
            if is_selected {
                canvas.fill_rounded_rect(*rect, CornerRadii::uniform(8.0), selected_colour);
            } else if is_hovered {
                canvas.fill_rounded_rect(*rect, CornerRadii::uniform(8.0), hover_colour);
            }
            if let Some(entry) = row.emoji_entries.get(*entry_index) {
                let metrics = tinshell_ui::text::measure_text(canvas, &entry.glyph, &glyph_style);
                let x = rect.x + (rect.width - metrics.logical_width) / 2.0;
                let y = rect.y + (rect.height - metrics.logical_height) / 2.0;
                canvas.draw_text(x, y, &entry.glyph, &glyph_style);
            }
        }
        let _ = cr.restore();
    }

    /// Build the hit map for the current layout.
    pub fn hit_map(&self, width: f64, height: f64, store: &ConfigStore) -> tinshell_ui::HitMap {
        let layout = self.layout(width, height, store);
        let mut hits = tinshell_ui::HitMap::new();
        hits.push(
            tinshell_ui::HitRegion::new(tinshell_ui::WidgetId(1), layout.entry_row).focusable(),
        );
        for slot in &layout.rows {
            let id = tinshell_ui::WidgetId(100 + slot.index as u64);
            hits.push(tinshell_ui::HitRegion::new(id, slot.rect).focusable());
            if let Some(prime) = slot.prime_rect {
                hits.push(tinshell_ui::HitRegion::new(
                    tinshell_ui::WidgetId(10_000 + slot.index as u64),
                    prime,
                ));
            }
            for (entry_index, rect) in &slot.emoji_cells {
                hits.push(tinshell_ui::HitRegion::new(
                    tinshell_ui::WidgetId(20_000 + *entry_index as u64),
                    *rect,
                ));
            }
        }
        hits
    }

    /// Activate one result row.
    pub fn activate_index(&mut self, index: usize, ctx: &SourceContext<'_>) -> Option<Activation> {
        let row = self.results.get(index)?.clone();
        if !row.emoji_entries.is_empty() {
            if self.selected != index {
                self.selected = index;
                return Some(Activation {
                    action: RowAction::Emoji,
                    hide: false,
                    selected: self.selected,
                    count: self.results.len(),
                    ran: true,
                });
            }
            self.emoji_confirm();
            return Some(Activation {
                action: RowAction::Emoji,
                hide: !self.visible,
                selected: self.selected,
                count: self.results.len(),
                ran: true,
            });
        }
        let action = row.action.clone();
        match action.clone() {
            RowAction::Refuse => {
                self.last_activation = Some(Activation {
                    action,
                    hide: false,
                    selected: index,
                    count: self.results.len(),
                    ran: true,
                });
                self.last_activation.clone()
            }
            RowAction::Preview => Some(Activation {
                action,
                hide: false,
                selected: index,
                count: self.results.len(),
                ran: false,
            }),
            RowAction::ApplyBang(prefix) => {
                let next = splice_bang_token(self.input.text(), &prefix);
                self.set_query(&next, ctx);
                Some(Activation {
                    action,
                    hide: false,
                    selected: self.selected,
                    count: self.results.len(),
                    ran: true,
                })
            }
            RowAction::SetQuery(query) => {
                self.set_query(&query, ctx);
                Some(Activation {
                    action,
                    hide: false,
                    selected: self.selected,
                    count: self.results.len(),
                    ran: true,
                })
            }
            RowAction::CommitQuery(query) => self.commit_recent_query(&query, ctx),
            RowAction::Copy(_) => {
                if let Some(query) = self.activation_query(&row, ctx) {
                    self.record_activation_history(&query);
                }
                self.hide();
                Some(Activation {
                    action,
                    hide: true,
                    selected: index,
                    count: self.results.len(),
                    ran: true,
                })
            }
            RowAction::Open(_)
            | RowAction::Launch { .. }
            | RowAction::Spawn(_)
            | RowAction::CreateOpen { .. } => {
                if let Some(query) = self.activation_query(&row, ctx) {
                    self.record_activation_history(&query);
                }
                self.hide();
                let activation = Activation {
                    action,
                    hide: true,
                    selected: index,
                    count: self.results.len(),
                    ran: true,
                };
                self.last_activation = Some(activation.clone());
                Some(activation)
            }
            RowAction::Emoji => None,
        }
    }

    fn commit_recent_query(&mut self, query: &str, ctx: &SourceContext<'_>) -> Option<Activation> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let mut probe = Combiner::new();
        let batch = probe.query_did_change(query, ctx);
        let executable = batch
            .results
            .first()
            .is_some_and(|row| row_executes(&row.action));
        if !executable {
            return Some(Activation {
                action: RowAction::Refuse,
                hide: false,
                selected: self.selected,
                count: self.results.len(),
                ran: false,
            });
        }
        self.recent_commit_snapshot = Some(RecentCommitSnapshot {
            query: query.to_string(),
            input_text: self.input.text().to_string(),
            cursor: self.input.cursor(),
            selection: self.input.selection(),
            selection_start: self.selection_start,
            selection_end: self.selection_end,
            results: self.results.clone(),
            selected: self.selected,
            noninteractive_deadline_ms: self.noninteractive_deadline_ms,
        });
        self.set_query(query, ctx);
        if self
            .results
            .first()
            .is_some_and(|row| row_executes(&row.action))
        {
            self.recent_commit_snapshot = None;
            return self.activate_index(0, ctx);
        }
        self.restore_recent_commit_snapshot(ctx);
        Some(Activation {
            action: RowAction::Refuse,
            hide: false,
            selected: self.selected,
            count: self.results.len(),
            ran: false,
        })
    }

    pub fn clear_recent_commit_snapshot(&mut self) {
        self.recent_commit_snapshot = None;
    }

    pub fn restore_recent_commit_snapshot(&mut self, ctx: &SourceContext<'_>) {
        let Some(snapshot) = self.recent_commit_snapshot.take() else {
            return;
        };
        if self.input.text().trim() != snapshot.query {
            return;
        }
        self.set_query(&snapshot.input_text, ctx);
        self.results = snapshot.results;
        self.selected = if self.results.is_empty() {
            0
        } else {
            snapshot.selected.min(self.results.len() - 1)
        };
        let max_cursor = snapshot.input_text.chars().count();
        self.input.set_cursor(snapshot.cursor.min(max_cursor));
        if let Some((start, end)) = snapshot.selection {
            self.input.set_selection(start, end);
        } else {
            self.input.clear_selection();
        }
        self.selection_start = snapshot.selection_start;
        self.selection_end = snapshot.selection_end;
        self.noninteractive_deadline_ms = snapshot.noninteractive_deadline_ms;
    }

    fn recent_query_for_row(&self, row: &LauncherRow, ctx: &SourceContext<'_>) -> Option<String> {
        if let RowAction::CommitQuery(query) = &row.action {
            let query = query.trim();
            return (!query.is_empty()).then(|| query.to_string());
        }
        self.history.iter().find_map(|entry| {
            let candidate = entry.trim();
            (!candidate.is_empty()
                && ctx
                    .apps
                    .search(candidate)
                    .into_iter()
                    .next()
                    .is_some_and(|app| app.id == row.id))
            .then(|| candidate.to_string())
        })
    }

    fn activation_query(&self, row: &LauncherRow, ctx: &SourceContext<'_>) -> Option<String> {
        let input = self.input.text();
        let trimmed = input.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        if let Some(query) = self.recent_query_for_row(row, ctx) {
            return Some(query);
        }
        let current = self.combiner.query().trim();
        (!current.is_empty()).then(|| current.to_string())
    }

    /// Commit the final settled executable query of a visible non-interactive
    /// chain, replacing an earlier provisional endpoint from the same chain.
    pub fn commit_noninteractive_async(&mut self, query: &str) {
        if !self.visible {
            return;
        }
        let query = query.trim();
        if query.is_empty() || self.input.text().trim() != query {
            return;
        }
        if !rows_settle_history(&self.results) {
            return;
        }
        self.noninteractive_deadline_ms = None;
        self.record_noninteractive_history(query);
    }

    fn record_activation_history(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        self.noninteractive_deadline_ms = None;
        self.suppress_noninteractive_hide = true;
        if let Some(previous) = self.provisional_history.take()
            && previous != query
        {
            self.history.retain(|entry| entry.trim() != previous);
        }
        self.record_history_entry(query);
    }

    fn record_noninteractive_history(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        if let Some(previous) = self.provisional_history.take() {
            if previous == query {
                self.provisional_history = Some(query.to_string());
                return;
            }
            self.history.retain(|entry| entry.trim() != previous);
        }
        let existed = self.history.iter().any(|entry| entry.trim() == query);
        self.record_history_entry(query);
        if !existed {
            self.provisional_history = Some(query.to_string());
        }
    }

    fn record_history_entry(&mut self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let before = self.history.clone();
        self.history.retain(|entry| entry.trim() != query);
        self.history.insert(0, query.clone());
        if self.history.len() > crate::state::HISTORY_LIMIT {
            self.history.truncate(crate::state::HISTORY_LIMIT);
        }
        if self.history != before {
            self.pending_history.push(query);
        }
    }

    /// Drain newly recorded queries for persistence.
    pub fn take_pending_history(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_history)
    }

    /// Update hover targets for a pointer position.
    pub fn pointer_move(
        &mut self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) {
        self.hovered_row = None;
        self.hovered_prime = None;
        self.hovered_emoji = None;
        let layout = self.layout(width, height, store);
        for slot in &layout.rows {
            for (entry_index, rect) in &slot.emoji_cells {
                if point_in(*rect, point) {
                    self.hovered_emoji = Some(*entry_index);
                    return;
                }
            }
            if let Some(prime) = slot.prime_rect
                && point_in(prime, point)
            {
                self.hovered_prime = Some(slot.index);
                self.hovered_row = Some(slot.index);
                return;
            }
            if point_in(slot.rect, point) {
                self.hovered_row = Some(slot.index);
                return;
            }
        }
    }

    pub fn pointer_leave(&mut self) {
        self.hovered_row = None;
        self.hovered_prime = None;
        self.hovered_emoji = None;
        self.text_dragging = false;
    }

    /// Press inside the entry to place the caret and anchor a drag selection.
    pub fn pointer_press_text(
        &mut self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        let layout = self.layout(width, height, store);
        if !point_in(layout.entry_row, point) {
            return false;
        }
        self.selection_start = None;
        self.selection_end = None;
        crate::v1_render::entry_press_at_x(self, &layout, point.x);
        self.text_dragging = true;
        true
    }

    /// Extend an active entry drag selection to pointer position.
    pub fn pointer_drag_text(
        &mut self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        if !self.text_dragging {
            return false;
        }
        let layout = self.layout(width, height, store);
        crate::v1_render::entry_drag_to_x(self, &layout, point.x);
        true
    }

    /// End an active entry drag selection.
    pub fn pointer_release_text(&mut self) -> bool {
        let was_dragging = self.text_dragging;
        self.text_dragging = false;
        was_dragging
    }

    pub fn activate_selected(&mut self, ctx: &SourceContext<'_>) -> Activation {
        let index = self.selected;
        let count = self.results.len();
        if let Some(activation) = self.activate_index(index, ctx) {
            return activation;
        }
        Activation {
            action: self
                .results
                .get(index)
                .map(|row| row.action.clone())
                .unwrap_or(RowAction::Refuse),
            hide: !self.visible,
            selected: index,
            count,
            ran: false,
        }
    }

    pub fn activate_selected_with(
        &mut self,
        pick_prime: bool,
        ctx: &SourceContext<'_>,
    ) -> Activation {
        let Some(row) = self.results.get(self.selected).cloned() else {
            return Activation {
                action: RowAction::Refuse,
                hide: false,
                selected: self.selected,
                count: self.results.len(),
                ran: false,
            };
        };
        let action = if pick_prime {
            row.run_prime.as_deref().cloned()
        } else {
            row.run_stack.as_deref().cloned()
        };
        let Some(action) = action else {
            return self.activate_selected(ctx);
        };
        let selected = self.selected;
        let count = self.results.len();
        if matches!(
            action,
            RowAction::Launch { .. } | RowAction::Open(_) | RowAction::Spawn(_)
        ) {
            if let Some(query) = self.activation_query(&row, ctx) {
                self.record_activation_history(&query);
            }
            self.hide();
        }
        let activation = Activation {
            action,
            hide: true,
            selected,
            count,
            ran: true,
        };
        self.last_activation = Some(activation.clone());
        activation
    }

    fn emoji_active_entry(&self) -> Option<String> {
        let index = self.emoji_row_index()?;
        self.results[index]
            .emoji_entries
            .get(self.emoji_selected)
            .map(|entry| entry.glyph.clone())
    }

    /// Shift+Enter on the active grid: buffer one glyph and stay open.
    pub fn emoji_append_pending(&mut self, store: &ConfigStore) -> bool {
        let Some(glyph) = self.emoji_active_entry() else {
            return false;
        };
        self.pending_glyphs.push(glyph.clone());
        self.pending_records.push(glyph);
        self.retarget_height(store);
        true
    }

    fn emoji_pick_selected(&mut self) -> bool {
        let Some(glyph) = self.emoji_active_entry() else {
            return false;
        };
        self.pending_records.push(glyph.clone());
        self.pending_insertion = Some(glyph);
        self.hide();
        true
    }

    fn emoji_commit_pending(&mut self) -> bool {
        if self.pending_glyphs.is_empty() {
            return false;
        }
        let glyphs = self.pending_glyphs.join("");
        self.pending_glyphs.clear();
        self.pending_insertion = Some(glyphs);
        self.hide();
        true
    }

    /// Plain Enter or plain click on the emoji grid.
    pub fn emoji_confirm(&mut self) -> bool {
        if !self.pending_glyphs.is_empty() {
            self.emoji_commit_pending()
        } else {
            self.emoji_pick_selected()
        }
    }

    fn handle_tab(&mut self, shift: bool, ctx: &SourceContext<'_>) -> bool {
        self.autofill.set_home(std::path::PathBuf::from(&ctx.home));
        if let Some(result) = self
            .autofill
            .on_tab_with(self.input.text(), shift, &path_extract)
        {
            self.input.set_text(&result.text);
            self.selection_start = Some(result.committed_len);
            self.selection_end = Some(result.text.chars().count());
            let batch = self.combiner.query_did_change(&result.text, ctx);
            self.apply_batch(batch, ctx.config);
            return true;
        }
        false
    }

    /// Apply a clipboard editing shortcut to the entry.
    pub fn handle_clipboard_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        ctx: &SourceContext<'_>,
        clipboard: &mut dyn tinshell_ui::TextClipboard,
    ) -> KeyOutcome {
        if !self.visible || self.emoji_grid_active() {
            return KeyOutcome::Unhandled;
        }
        if self
            .input
            .handle_key_with_clipboard(&key, &modifiers, clipboard)
        {
            self.selection_start = None;
            self.selection_end = None;
            let text = self.input.text().to_string();
            self.autofill.on_input(&text);
            let batch = self.combiner.query_did_change(&text, ctx);
            self.apply_batch(batch, ctx.config);
            KeyOutcome::Handled
        } else {
            KeyOutcome::Unhandled
        }
    }

    /// Dispatch one key event.
    pub fn handle_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        ctx: &SourceContext<'_>,
    ) -> KeyOutcome {
        if !self.visible {
            return KeyOutcome::Unhandled;
        }
        if modifiers.ctrl {
            self.ctrl_held = true;
        }
        if modifiers.shift {
            self.shift_held = true;
        }
        match key {
            Key::Escape => {
                self.hide();
                KeyOutcome::Hide
            }
            Key::Enter => {
                if modifiers.ctrl {
                    let activation = self.activate_selected_with(true, ctx);
                    KeyOutcome::Activate(activation)
                } else if modifiers.shift {
                    if self.emoji_grid_active() {
                        self.emoji_append_pending(ctx.config);
                        KeyOutcome::Handled
                    } else {
                        let activation = self.activate_selected_with(false, ctx);
                        KeyOutcome::Activate(activation)
                    }
                } else if self.results.is_empty()
                    || matches!(
                        self.results.get(self.selected).map(|row| &row.action),
                        Some(RowAction::Refuse | RowAction::Preview | RowAction::SetQuery(_))
                    )
                {
                    KeyOutcome::Handled
                } else {
                    let activation = self.activate_selected(ctx);
                    if activation.hide || matches!(activation.action, RowAction::CommitQuery(_)) {
                        KeyOutcome::Activate(activation)
                    } else {
                        KeyOutcome::Handled
                    }
                }
            }
            Key::Tab => {
                if modifiers.shift {
                    if self.handle_tab(true, ctx) {
                        return KeyOutcome::Handled;
                    }
                    self.move_selection(-1, ctx.config);
                } else if self.handle_tab(false, ctx) {
                    return KeyOutcome::Handled;
                } else {
                    self.move_selection(1, ctx.config);
                }
                KeyOutcome::Handled
            }
            Key::Down => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(config::emoji_columns(ctx.config) as i32, ctx.config);
                } else {
                    self.move_selection(1, ctx.config);
                }
                KeyOutcome::Handled
            }
            Key::Up => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(
                        -(config::emoji_columns(ctx.config) as i32),
                        ctx.config,
                    );
                } else {
                    self.move_selection(-1, ctx.config);
                }
                KeyOutcome::Handled
            }
            Key::Left => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(-1, ctx.config);
                    KeyOutcome::Handled
                } else {
                    self.autofill.reset();
                    self.selection_start = None;
                    self.selection_end = None;
                    self.input.handle_key(&key, &modifiers);
                    KeyOutcome::Handled
                }
            }
            Key::Right => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(1, ctx.config);
                    KeyOutcome::Handled
                } else if let Some(query) = self
                    .results
                    .get(self.selected)
                    .and_then(|row| self.recent_query_for_row(row, ctx))
                {
                    self.set_query(&query, ctx);
                    KeyOutcome::Handled
                } else {
                    self.autofill.set_home(std::path::PathBuf::from(&ctx.home));
                    if let Some(result) = self
                        .autofill
                        .on_accept_with(self.input.text(), &path_extract)
                    {
                        self.input.set_text(&result.text);
                        self.selection_start = None;
                        self.selection_end = None;
                        KeyOutcome::Handled
                    } else {
                        self.selection_start = None;
                        self.selection_end = None;
                        self.input.handle_key(&key, &modifiers);
                        KeyOutcome::Handled
                    }
                }
            }
            other => {
                if self.input.handle_key(&other, &modifiers) {
                    self.selection_start = None;
                    self.selection_end = None;
                    let text = self.input.text().to_string();
                    self.autofill.on_input(&text);
                    let batch = self.combiner.query_did_change(&text, ctx);
                    self.apply_batch(batch, ctx.config);
                    KeyOutcome::Handled
                } else {
                    KeyOutcome::Unhandled
                }
            }
        }
    }

    /// Apply one click at a logical point. Returns an activation when the click
    /// lands on a row that activates.
    pub fn click(
        &mut self,
        point: tinshell_draw::Point,
        shift: bool,
        width: f64,
        height: f64,
        ctx: &SourceContext<'_>,
    ) -> Option<Activation> {
        let layout = self.layout(width, height, ctx.config);
        let sx = layout.card.width / (layout.card.width + 12.0);
        let sy = layout.card.height / (layout.card.height + 12.0);
        let content = Rect::new(
            layout.card.x + 6.0 * sx,
            layout.card.y + 6.0 * sy,
            layout.card.width * sx,
            layout.card.height * sy,
        );
        if !point_in(content, point) {
            self.hide();
            return None;
        }
        if point_in(layout.entry_row, point) {
            self.selection_start = None;
            self.selection_end = None;
            crate::v1_render::entry_press_at_x(self, &layout, point.x);
            return None;
        }
        for slot in &layout.rows {
            for (entry_index, rect) in &slot.emoji_cells {
                if point_in(*rect, point) {
                    self.emoji_selected = *entry_index;
                    if shift {
                        self.emoji_append_pending(ctx.config);
                        return None;
                    }
                    self.emoji_confirm();
                    return None;
                }
            }
            if let Some(prime) = slot.prime_rect
                && point_in(prime, point)
            {
                self.selected = slot.index;
                return Some(self.activate_selected_with(true, ctx));
            }
            if point_in(slot.rect, point) {
                let now = std::time::Instant::now();
                if let Some((index, at)) = self.last_click
                    && index == slot.index
                    && now.duration_since(at) < CLICK_DEBOUNCE
                {
                    self.last_click = Some((index, now));
                    return None;
                }
                self.last_click = Some((slot.index, now));
                self.selected = slot.index;
                return self.activate_index(slot.index, ctx);
            }
        }
        None
    }

    pub fn reset_click_count(&mut self) {
        self.last_click = None;
    }

    pub fn handle_scroll(
        &mut self,
        point: tinshell_draw::Point,
        dy: f64,
        unit: ScrollUnit,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        let layout = self.layout(width, height, store);
        for slot in &layout.rows {
            if let Some(grid) = slot.grid_rect
                && point_in(grid, point)
            {
                return self.apply_emoji_scroll(unit, dy, store);
            }
        }
        if point_in(layout.list, point) {
            return self.apply_list_scroll(unit, dy, store);
        }
        false
    }

    /// Cancel kinetic scrolling on both launcher surfaces.
    pub fn cancel_flicks(&mut self) {
        self.flick_list.cancel();
        self.flick_list_px = 0.0;
        self.flick_emoji.cancel();
        self.flick_emoji_px = 0.0;
    }

    /// Feed one touchpad sample into the list or emoji grid under `point`.
    #[allow(clippy::too_many_arguments)]
    pub fn touchpad_scroll(
        &mut self,
        point: tinshell_draw::Point,
        dx: f64,
        dy: f64,
        source: tinshell_ui::scroll::ScrollSource,
        stop: bool,
        timestamp_ms: u64,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        let layout = self.layout(width, height, store);
        let on_emoji = layout
            .rows
            .iter()
            .any(|slot| slot.grid_rect.is_some_and(|grid| point_in(grid, point)));
        if on_emoji {
            self.flick_emoji.input(dx, dy, source, stop, timestamp_ms);
            if dy != 0.0 || dx != 0.0 {
                self.flick_emoji_px += dy;
                self.apply_emoji_pixel_scroll(store);
            }
            return true;
        }
        if point_in(layout.list, point) {
            self.flick_list.input(dx, dy, source, stop, timestamp_ms);
            if dy != 0.0 || dx != 0.0 {
                self.flick_list_px += dy;
                self.apply_list_pixel_scroll(store);
            }
            return true;
        }
        false
    }

    fn apply_list_pixel_scroll(&mut self, store: &ConfigStore) -> bool {
        let pitch = self.list_pitch(store).max(1.0);
        let steps = (self.flick_list_px / pitch).trunc() as i32;
        if steps == 0 || self.results.is_empty() {
            return false;
        }
        self.flick_list_px -= steps as f64 * pitch;
        self.selected = step_selection(self.selected, steps, self.results.len());
        self.follow_selection_animated(store);
        true
    }

    fn apply_emoji_pixel_scroll(&mut self, store: &ConfigStore) -> bool {
        let pitch = EMOJI_ROW_PITCH.max(1.0);
        let steps = (self.flick_emoji_px / pitch).trunc() as i32;
        if steps == 0 {
            return false;
        }
        self.flick_emoji_px -= steps as f64 * pitch;
        let rows = self.emoji_grid_rows_for(store);
        let visible = config::emoji_visible_rows(store);
        let next = clamp_offset(self.emoji_scroll_row as f64 + steps as f64, rows, visible);
        if next as usize == self.emoji_scroll_row {
            return false;
        }
        self.emoji_scroll_row = next as usize;
        true
    }

    /// Advance kinetic glides on both launcher surfaces.
    pub fn advance_flicks(&mut self, now_ms: u64, store: &ConfigStore) -> bool {
        let mut changed = false;
        if self.flick_list.is_active() {
            let mut residual = self.flick_list_px;
            let _ = self.flick_list.advance(now_ms as f64, |_dx, dy| {
                residual += dy;
                (0.0, dy)
            });
            self.flick_list_px = residual;
            changed |= self.apply_list_pixel_scroll(store);
        }
        if self.flick_emoji.is_active() {
            let mut residual = self.flick_emoji_px;
            let _ = self.flick_emoji.advance(now_ms as f64, |_dx, dy| {
                residual += dy;
                (0.0, dy)
            });
            self.flick_emoji_px = residual;
            changed |= self.apply_emoji_pixel_scroll(store);
        }
        changed
    }

    /// JSON for `launcher debug entry`.
    pub fn debug_entry(&self) -> String {
        let text = self.input.text().to_string();
        let (start, end) = match self.selection_range_chars() {
            Some((start, end)) => (start as i64, end as i64),
            None => (-1, -1),
        };
        serde_json::json!({
            "text": text,
            "cursor": self.input.cursor(),
            "selectionStart": start,
            "selectionEnd": end,
        })
        .to_string()
    }

    /// Run a hidden debug query. Errors are returned as the JSON payload.
    pub fn start_debug_query(
        &mut self,
        text: &str,
        ctx: &SourceContext<'_>,
    ) -> Result<(), &'static str> {
        if self.visible {
            return Err("launcher is open");
        }
        if text.trim().is_empty() {
            return Err("empty query");
        }
        let batch = self.combiner.query_did_change(text, ctx);
        self.apply_batch(batch, ctx.config);
        Ok(())
    }

    /// Serialize the settled query state for `launcher debug query`.
    pub fn debug_snapshot(&self, ctx: &SourceContext<'_>, width: f64, height: f64) -> String {
        let layout = self.layout(width, height, ctx.config);
        let natural = layout.card.height;
        serde_json::json!({
            "rows": self.results.iter().map(|row| serde_json::json!({
                "title": row.title,
                "description": row.description.clone().unwrap_or_default(),
                "preview": row.preview,
            })).collect::<Vec<_>>(),
            "selected": self.selected,
            "offset": json_num(self.scroll_offset),
            "viewportPx": json_num(self.viewport_height(ctx.config)),
            "listHeight": config::list_height(ctx.config),
            "adjustment": json_num(layout.list_offset_px(self.scroll_offset)),
            "cardHeight": json_num(natural),
            "naturalHeight": json_num(natural),
            "shownHeight": json_num(height),
        })
        .to_string()
    }

    /// JSON for `launcher debug query`.
    pub fn debug_query(
        &mut self,
        text: &str,
        ctx: &SourceContext<'_>,
        width: f64,
        height: f64,
    ) -> String {
        if let Err(error) = self.start_debug_query(text, ctx) {
            return serde_json::json!({ "error": error }).to_string();
        }
        self.debug_snapshot(ctx, width, height)
    }

    /// JSON for `launcher debug scroll`.
    pub fn debug_scroll(
        &mut self,
        unit: &str,
        dy: f64,
        target: &str,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> String {
        let mut consumed = false;
        if unit != "status" {
            let scroll_unit = if unit == "wheel" {
                ScrollUnit::Wheel
            } else {
                ScrollUnit::Surface
            };
            consumed = if target == "grid" {
                self.apply_emoji_scroll(scroll_unit, dy, store)
            } else {
                self.apply_list_scroll(scroll_unit, dy, store)
            };
        }
        let layout = self.layout(width, height, store);
        let grid_rows = self.emoji_grid_rows_for(store);
        let grid_viewport = emoji_grid_height(config::emoji_visible_rows(store));
        let rows = if target == "grid" {
            grid_rows
        } else {
            self.results.len()
        };
        let offset = if target == "grid" {
            self.emoji_scroll_row as f64
        } else {
            self.scroll_offset
        };
        let adjustment = if target == "grid" {
            self.emoji_scroll_row as f64 * EMOJI_ROW_PITCH
        } else {
            layout.list_offset_px(self.scroll_offset)
        };
        let viewport_px = if target == "grid" {
            grid_viewport
        } else {
            self.viewport_height(store)
        };
        serde_json::json!({
            "target": target,
            "consumed": consumed,
            "selected": self.selected,
            "rows": rows,
            "offset": json_num(offset),
            "adjustment": json_num(adjustment),
            "viewportPx": json_num(viewport_px),
            "cardHeight": json_num(layout.card.height),
            "grid": {
                "rows": grid_rows,
                "offset": self.emoji_scroll_row,
                "adjustment": json_num(self.emoji_scroll_row as f64 * EMOJI_ROW_PITCH),
                "viewportPx": json_num(grid_viewport),
            },
        })
        .to_string()
    }

    /// True when the point lies over the card.
    pub fn point_in_card(
        &self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        point_in(self.layout(width, height, store).card, point)
    }
}

fn path_extract(text: &str) -> Option<String> {
    if let Some(arg) = path_bang_argument(text) {
        return Some(arg);
    }
    if is_path_shaped(text) {
        return Some(text.trim().to_string());
    }
    None
}

fn json_num(value: f64) -> serde_json::Value {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        serde_json::Value::from(value as i64)
    } else {
        serde_json::Value::from(value)
    }
}

fn point_in(rect: Rect, point: tinshell_draw::Point) -> bool {
    point.x >= rect.x && point.x < rect.right() && point.y >= rect.y && point.y < rect.bottom()
}

fn parse_paint(text: &str, fallback: Paint) -> Paint {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && let Some(info) = parse_colour(hex)
    {
        return Paint::from_rgb8(info.r, info.g, info.b, info.a);
    }
    if let Some(info) = parse_colour(trimmed) {
        return Paint::from_rgb8(info.r, info.g, info.b, info.a);
    }
    fallback
}

fn icon_glyph(name: &str) -> &'static str {
    match name {
        "insert-link" => "\u{f0c1}",
        "folder" | "folder-new" | "folder-new-symbolic" => "\u{e5ff}",
        "file" | "document-new" | "text-x-generic" => "\u{f15c}",
        "firefox" => "\u{e745}",
        "chromium" => "\u{f268}",
        "accessories-calculator" => "\u{f1ec}",
        "x-office-calendar" | "appointment-soon" | "clock" => "\u{f073}",
        "utilities-terminal" => "\u{f120}",
        "dialog-warning" => "\u{f071}",
        "dialog-password" | "security-high" => "\u{f023}",
        "network-server" => "\u{f233}",
        "camera-photo" => "\u{f030}",
        "applications-graphics" => "\u{f1fc}",
        "applications-development" => "\u{f121}",
        "applications-multimedia" | "video-x-generic" => "\u{f03d}",
        "package-x-generic" => "\u{f1b2}",
        "system-search" | "help-browser" => "\u{f002}",
        "window-close" => "\u{f00d}",
        "audio-volume-high" => "\u{f028}",
        "document-open-recent" => "\u{f1da}",
        "vscode" => "\u{e70c}",
        _ => "\u{f2db}",
    }
}

fn truncate_for_width(text: &str, width: f64, px_per_char: f64) -> String {
    let cap = cap_chars(width, px_per_char);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= cap {
        return text.to_string();
    }
    let mut out: String = chars.into_iter().take(cap.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn preview_desc_style(style: &UiStyle, selected: bool, width: f64) -> TextStyle {
    let colour = if selected {
        Paint::from_rgb8(255, 255, 255, 0.8)
    } else {
        style.ink_faint
    };
    let mut text = style_text(style, 10.0, colour, TextStyleWeight::Normal);
    text.wrap_width = Some(width.max(1.0));
    text.ellipsize = true;
    text
}

/// Window within which a repeat press on the same row counts as a double-click.
const CLICK_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(400);

/// Whether a result row belongs to the emoji section.
pub fn is_emoji_row(row: &LauncherRow) -> bool {
    row.category == RowCategory::Emoji
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combiner::test_support::Fixture;
    use crate::types::EmojiEntry;
    use tinshell_draw::Point;

    fn emoji_row(count: usize) -> LauncherRow {
        let mut row = LauncherRow::new(
            "emoji-section",
            format!("Emoji - {count} recents"),
            RowCategory::Emoji,
        )
        .action(RowAction::Emoji);
        row.emoji_entries = (0..count)
            .map(|index| EmojiEntry {
                glyph: "😀".into(),
                name: format!("smile {index}"),
                keywords: vec![],
            })
            .collect();
        row
    }

    fn app_row(index: usize) -> LauncherRow {
        let mut row = LauncherRow::new(
            format!("app:{index}"),
            format!("App {index}"),
            RowCategory::App,
        )
        .description("A sample application")
        .icon("applications-development")
        .action(RowAction::Spawn(vec!["app".into()]));
        row.run_prime = Some(Box::new(RowAction::Spawn(vec!["prime".into()])));
        row.run_stack = Some(Box::new(RowAction::Spawn(vec!["stack".into()])));
        row
    }

    #[test]
    fn layout_centres_card_and_caps_list_height() {
        let fixture = Fixture::new("window-layout");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        let empty = window.layout(620.0, 420.0, &fixture.config);
        assert_eq!(empty.card.width, 620.0);
        assert_eq!(empty.card.x, 0.0);
        assert_eq!(empty.card.height, 48.0);
        assert_eq!(empty.list.height, 0.0);
        assert_eq!(empty.card.y, 0.0);

        window.results = (0..10).map(app_row).collect();
        let layout = window.layout(620.0, 420.0, &fixture.config);
        assert_eq!(layout.row_pitch, 48.0);
        assert!(layout.list_viewport_height > 0.0);
        assert!(layout.list.height > 0.0);
        assert_eq!(layout.card.height, 288.0);
        assert_eq!(layout.card.x, 0.0);
        assert_eq!(layout.card.y, 0.0);
        assert!(layout.rows[0].prime_rect.is_some());
    }

    #[test]
    fn emoji_layout_uses_pitch_and_visible_rows() {
        let fixture = Fixture::new("window-emoji-layout");
        let mut window = LauncherWindow::new();
        window.results = vec![emoji_row(40)];
        window.selected = 0;
        let layout = window.layout(620.0, 420.0, &fixture.config);
        let slot = &layout.rows[0];
        assert_eq!(slot.emoji_cells.len(), 32);
        assert!(slot.grid_rect.unwrap().height > 0.0);
        assert_eq!(window.emoji_grid_rows(&fixture.config), 5);
        window.emoji_scroll_row = 1;
        let scrolled = window.layout(620.0, 420.0, &fixture.config);
        assert_eq!(scrolled.rows[0].emoji_cells.len(), 32);
        assert_eq!(scrolled.rows[0].emoji_cells[0].0, 8);
        assert_eq!(scrolled.rows[0].emoji_cells[0].1.y, slot.emoji_cells[0].1.y);
    }

    #[test]
    fn emoji_visible_rows_follow_the_configured_row_limit_above_five() {
        let mut fixture = Fixture::new("window-emoji-rows");
        let Some(live) = fixture.config.get("grid.visibleRows").cloned() else {
            panic!("configured visible rows present");
        };
        fixture
            .config
            .set("grid.visibleRows", serde_json::json!(6))
            .unwrap();
        let mut window = LauncherWindow::new();
        window.results = vec![emoji_row(64)];
        window.selected = 0;
        let layout = window.layout(620.0, 420.0, &fixture.config);
        assert_eq!(
            layout.rows[0].emoji_cells.len(),
            48,
            "six visible rows of eight columns"
        );
        window.emoji_scroll_row = 2;
        let scrolled = window.layout(620.0, 420.0, &fixture.config);
        assert_eq!(scrolled.rows[0].emoji_cells.len(), 48);
        assert_eq!(scrolled.rows[0].emoji_cells[0].0, 16);
        assert_eq!(live, serde_json::json!(4));
    }

    #[test]
    fn navigation_wraps_and_emoji_grid_moves_by_rows() {
        let fixture = Fixture::new("window-nav");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results = vec![emoji_row(80)];
        window.selected = 0;
        window.move_emoji_selection(-1, &fixture.config);
        assert_eq!(window.emoji_selected, 79);
        window.move_emoji_selection(1, &fixture.config);
        assert_eq!(window.emoji_selected, 0);
        window.move_emoji_selection(40, &fixture.config);
        assert_eq!(window.emoji_selected, 40);
        assert_eq!(window.emoji_scroll_row, 2);
        window.results = (0..3).map(app_row).collect();
        window.selected = 0;
        window.move_selection(-1, &fixture.config);
        assert_eq!(window.selected, 2);
        window.move_selection(1, &fixture.config);
        assert_eq!(window.selected, 0);
    }

    #[test]
    fn shift_enter_buffers_and_plain_enter_commits_emoji() {
        let fixture = Fixture::new("window-emoji-commit");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results = vec![emoji_row(8)];
        window.selected = 0;
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        window.handle_key(Key::Enter, shift, &ctx);
        assert_eq!(window.pending_glyphs, vec!["😀"]);
        assert!(window.visible);
        window.emoji_selected = 1;
        window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert_eq!(window.pending_insertion.as_deref(), Some("😀"));
        assert!(!window.visible);
        assert_eq!(window.pending_records.len(), 1);
    }

    #[test]
    fn ctrl_a_and_shift_arrows_drive_entry_selection_and_caret_blink() {
        let fixture = Fixture::new("window-selection");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results.clear();
        window.selected = 0;
        window.input.set_text("term");
        assert_eq!(window.entry_selection(), None);
        window.handle_key(
            Key::Character('a'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            &ctx,
        );
        assert_eq!(window.entry_selection(), Some((0, 4)));
        window.input.set_text("term");
        window.results.clear();
        window.selected = 0;
        window.handle_key(
            Key::Left,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            &ctx,
        );
        assert_eq!(window.entry_selection(), Some((3, 4)));
        window.input.set_text("term");
        window.height_anim = None;
        window.scroll_anim = None;
        window.spinner.reset();
        window.focused = true;
        window.show_cursor = true;
        window.anim_clock_ms = 0;
        window.reset_cursor_blink(0);
        assert!(window.cursor_blink_visible());
        assert_eq!(window.next_animation_deadline_ms(0), Some(900));
        window.tick(1050);
        assert!(window.cursor_blink_visible());
        assert!((window.cursor_blink_opacity() - 0.5).abs() < 1e-6);
        assert_eq!(window.next_animation_deadline_ms(1050), Some(1066));
        window.tick(1200);
        assert!(!window.cursor_blink_visible());
        assert_eq!(window.next_animation_deadline_ms(1200), Some(1500));
        window.tick(1500);
        assert_eq!(window.next_animation_deadline_ms(1500), Some(1516));
        window.tick(1800);
        assert!(window.cursor_blink_visible());
        window.tick(10_001);
        assert!(window.cursor_blink_visible());
        assert_eq!(window.next_animation_deadline_ms(10_001), None);
    }

    #[test]
    fn show_after_hide_restores_focused_caret_state() {
        let fixture = Fixture::new("window-caret-reopen");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.tick(0);
        assert!(window.focused);
        assert!(window.show_cursor);
        assert!(window.cursor_blink_visible());
        assert_eq!(window.next_animation_deadline_ms(0), Some(900));

        window.hide();
        assert!(!window.focused);
        assert!(!window.show_cursor);
        assert_eq!(window.next_animation_deadline_ms(600), None);

        window.tick(1_000);
        window.show(&ctx);
        window.tick(1_000);
        assert!(window.visible);
        assert!(window.focused);
        assert!(window.show_cursor);
        assert!(window.cursor_blink_visible());
        assert_eq!(window.next_animation_deadline_ms(1_000), Some(1_900));
    }

    #[test]
    fn ctrl_word_editing_and_selection_move_entry() {
        let fixture = Fixture::new("window-word-edit");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results.clear();
        window.input.set_text("alpha beta");
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        window.handle_key(Key::Backspace, ctrl, &ctx);
        assert_eq!(window.input.text(), "alpha ");
        window.input.set_text("alpha beta");
        window.input.set_cursor(0);
        window.results.clear();
        window.handle_key(Key::Right, ctrl, &ctx);
        assert_eq!(window.input.cursor(), 6);
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        window.handle_key(Key::Left, ctrl_shift, &ctx);
        assert_eq!(window.entry_selection(), Some((0, 6)));
    }

    #[test]
    fn wheel_scroll_steps_list_selection_and_hands_continuous_to_scroller() {
        let fixture = Fixture::new("window-scroll");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results = (0..10).map(app_row).collect();
        window.selected = 0;
        assert!(window.apply_list_scroll(ScrollUnit::Wheel, 1.0, &fixture.config));
        assert_eq!(window.selected, 1);
        assert!(!window.apply_list_scroll(ScrollUnit::Surface, -40.0, &fixture.config));
        let grid = window.apply_emoji_scroll(ScrollUnit::Wheel, 1.0, &fixture.config);
        assert!(grid);
        assert_eq!(window.emoji_scroll_row, 0);
    }

    #[test]
    fn debug_scroll_reports_list_and_grid_numbers() {
        let fixture = Fixture::new("window-debug-scroll");
        let mut window = LauncherWindow::new();
        window.results = vec![emoji_row(80)];
        window.selected = 0;
        let json: serde_json::Value = serde_json::from_str(&window.debug_scroll(
            "wheel",
            1.0,
            "grid",
            620.0,
            420.0,
            &fixture.config,
        ))
        .unwrap();
        assert_eq!(json["consumed"], true);
        assert_eq!(json["rows"], 10);
        assert_eq!(json["offset"], 1);
        window.results = (0..10).map(app_row).collect();
        window.selected = 0;
        let surface: serde_json::Value = serde_json::from_str(&window.debug_scroll(
            "surface",
            -40.0,
            "list",
            620.0,
            420.0,
            &fixture.config,
        ))
        .unwrap();
        assert_eq!(surface["consumed"], false);
        let list: serde_json::Value = serde_json::from_str(&window.debug_scroll(
            "wheel",
            1.0,
            "list",
            620.0,
            420.0,
            &fixture.config,
        ))
        .unwrap();
        assert_eq!(list["selected"], 1);
        assert_eq!(list["consumed"], true);
    }

    #[test]
    fn escape_closes_and_discards_pending_buffer() {
        let fixture = Fixture::new("window-escape");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results = vec![emoji_row(4)];
        window.selected = 0;
        window.emoji_append_pending(&fixture.config);
        assert!(window.visible);
        let outcome = window.handle_key(Key::Escape, Modifiers::default(), &ctx);
        assert_eq!(outcome, KeyOutcome::Hide);
        assert!(!window.visible);
        assert!(window.pending_glyphs.is_empty());
    }

    #[test]
    fn click_outside_closes_and_row_click_activates() {
        let fixture = Fixture::new("window-click");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results = (0..3).map(app_row).collect();
        window.click(Point::new(1.0, 1.0), false, 620.0, 420.0, &ctx);
        assert!(!window.visible);
        window.show(&ctx);
        window.results = (0..3).map(app_row).collect();
        let layout = window.layout(620.0, 420.0, &fixture.config);
        let centre = Point::new(layout.rows[1].rect.x + 5.0, layout.rows[1].rect.y + 5.0);
        let activation = window.click(centre, false, 620.0, 420.0, &ctx).unwrap();
        assert_eq!(activation.selected, 1);
        assert_eq!(activation.action, RowAction::Spawn(vec!["app".into()]));
        assert!(!window.visible);
    }

    #[test]
    fn repeated_row_click_ignores_double_press_and_expires() {
        let fixture = Fixture::new("window-click-debounce");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.results =
            vec![LauncherRow::new("refuse", "Refuse", RowCategory::App).action(RowAction::Refuse)];
        let layout = window.layout(620.0, 420.0, &fixture.config);
        let point = Point::new(layout.rows[0].rect.x + 5.0, layout.rows[0].rect.y + 5.0);
        assert!(window.click(point, false, 620.0, 420.0, &ctx).is_some());
        assert!(window.click(point, false, 620.0, 420.0, &ctx).is_none());
        window.last_click = Some((
            0,
            std::time::Instant::now() - std::time::Duration::from_millis(500),
        ));
        assert!(window.click(point, false, 620.0, 420.0, &ctx).is_some());
    }

    #[test]
    fn tab_autofill_rewrites_bang_argument_with_ghost_selection() {
        let fixture = Fixture::new("window-autofill");
        std::fs::create_dir_all(fixture.dir.join("scripts")).unwrap();
        std::fs::write(fixture.dir.join("scripts/ensure-media-open.sh"), "").unwrap();
        std::fs::create_dir_all(fixture.dir.join("home/bio")).unwrap();
        std::fs::write(fixture.dir.join("home/bio/Chapter 1.pdf"), "x").unwrap();
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        window.set_query("!p ~/bio/chap", &ctx);
        let outcome = window.handle_key(Key::Tab, Modifiers::default(), &ctx);
        assert_eq!(outcome, KeyOutcome::Handled);
        assert!(window.input.text().contains("Chapter 1.pdf"));
        assert!(window.selection_start.is_some());
        let debug: serde_json::Value = serde_json::from_str(&window.debug_entry()).unwrap();
        assert!(debug["selectionEnd"].as_i64().unwrap() > 0);
    }

    #[test]
    fn pending_glyph_buffer_retargets_height_and_settles_on_the_animation_deadline() {
        let fixture = Fixture::new("window-pending-height");
        let mut window = LauncherWindow::new();
        window.visible = true;
        window.focused = false;
        window.show_cursor = false;
        window.set_card_width(1208.0);
        window.results = vec![emoji_row(40)];
        window.selected = 0;
        window.retarget_height(&fixture.config);
        let base = window.current_height();
        assert_eq!(
            base,
            crate::v1_render::target_height_for_width(&window, &fixture.config, 1208.0)
        );
        window.anim_clock_ms = 0;
        assert!(window.emoji_append_pending(&fixture.config));
        let target = crate::v1_render::target_height_for_width(&window, &fixture.config, 1208.0);
        assert_eq!(target, base + 22.0);
        assert_eq!(window.current_height(), base);
        assert_eq!(window.next_animation_deadline_ms(0), Some(16));
        let mut now = 0;
        while let Some(deadline) = window.next_animation_deadline_ms(now) {
            now = deadline;
            window.tick(now);
            assert!(now <= 180);
        }
        assert_eq!(now, 180);
        assert_eq!(window.current_height(), target);
    }

    #[test]
    fn animated_height_eases_endpoints_and_stays_monotonic() {
        assert_eq!(animated_height(36.0, 262.0, 0.0), 36.0);
        assert_eq!(animated_height(36.0, 262.0, 1.0), 262.0);
        assert_eq!(animated_height(36.0, 262.0, 0.5), 149.0);
        let mut previous = animated_height(36.0, 262.0, 0.0);
        for step in 1..=10 {
            let next = animated_height(36.0, 262.0, step as f64 / 10.0);
            assert!(next >= previous, "height decreased at step {step}");
            previous = next;
        }
    }

    #[test]
    fn rendered_states_are_deterministic_pngs() {
        let fixture = Fixture::new("window-render");
        let ctx = fixture.context(&[]);
        let mut window = LauncherWindow::new();
        window.show(&ctx);
        let target = RenderTarget::new(620.0, 420.0, 1.0);
        let empty = window.render_png(target, &fixture.config).unwrap();
        assert!(empty.starts_with(&[0x89, b'P', b'N', b'G']));
        assert_eq!(empty, window.render_png(target, &fixture.config).unwrap());

        window.set_query("1 cup to ml", &ctx);
        let results = window.render_png(target, &fixture.config).unwrap();
        assert_ne!(results, empty);
        assert_eq!(results, window.render_png(target, &fixture.config).unwrap());

        window.results = vec![app_row(0).preview()];
        window.results[0].title = "ArchWiki: greetd".into();
        window.results[0].description =
            Some("greetd is a minimal and flexible login manager daemon.".into());
        assert_eq!(
            window.render_png(target, &fixture.config).unwrap(),
            window.render_png(target, &fixture.config).unwrap()
        );

        window.results = vec![emoji_row(40)];
        window.selected = 0;
        window.emoji_scroll_row = 1;
        window.pending_glyphs = vec!["😀".into()];
        let grid = window.render_png(target, &fixture.config).unwrap();
        assert_eq!(grid, window.render_png(target, &fixture.config).unwrap());

        window.results = (0..12).map(app_row).collect();
        window.selected = 8;
        window.follow_selection_with_config(&fixture.config);
        assert!(window.scroll_offset > 0.0);
        let scrolled = window
            .render_png(RenderTarget::new(620.0, 420.0, 2.0), &fixture.config)
            .unwrap();
        assert_eq!(
            scrolled,
            window
                .render_png(RenderTarget::new(620.0, 420.0, 2.0), &fixture.config)
                .unwrap()
        );
    }

    #[test]
    fn list_scroll_offset_shifts_painted_rows_within_the_viewport() {
        let mut fixture = Fixture::new("window-render-scroll");
        fixture
            .config
            .set("listHeight", serde_json::json!(3))
            .unwrap();
        let mut window = LauncherWindow::new();
        window.visible = true;
        window.results = (0..8).map(app_row).collect();
        window.selected = 0;
        window.scroll_offset = 0.0;
        let target = RenderTarget::new(456.0, 180.0, 1.0);
        let top = window.render_png(target, &fixture.config).unwrap();
        window.scroll_offset = 2.0;
        window.selected = 2;
        let scrolled = window.render_png(target, &fixture.config).unwrap();
        assert_ne!(top, scrolled, "scrolled rows must paint at shifted offsets");
        window.scroll_offset = 5.0;
        let bottom = window.render_png(target, &fixture.config).unwrap();
        window.scroll_offset = 99.0;
        assert_eq!(
            bottom,
            window.render_png(target, &fixture.config).unwrap(),
            "scroll offset clamps to the list range"
        );
    }

    #[test]
    fn rendered_history_and_busy_states_are_deterministic() {
        let fixture = Fixture::new("window-render-history");
        let mut window = LauncherWindow::new();
        window.history = vec!["firefox".into(), "1 cup to ml".into()];
        window.results =
            crate::sources::history::history_rows("fire", &window.history, &fixture.apps);
        window.selected = 0;
        let target = RenderTarget::new(620.0, 420.0, 1.0);
        let history_png = window.render_png(target, &fixture.config).unwrap();
        assert_eq!(
            history_png,
            window.render_png(target, &fixture.config).unwrap()
        );
        window.results = vec![app_row(0)];
        window.busy = false;
        let idle = window.render_png(target, &fixture.config).unwrap();
        window.busy = true;
        let busy = window.render_png(target, &fixture.config).unwrap();
        assert_ne!(idle, busy);
        assert_eq!(busy, window.render_png(target, &fixture.config).unwrap());
    }

    #[test]
    fn recent_query_activation_keeps_conversion_noop_and_launches_app() {
        let mut fixture = Fixture::new("window-history-activation");
        std::fs::write(
            fixture.dir.join("apps/annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));

        let history = vec!["1 cup to ml".to_string(), "annotate".to_string()];
        let ctx = fixture.context(&history);
        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.visible = true;
        window.set_query("1 c", &ctx);
        let history_index = window
            .results
            .iter()
            .position(|row| row.category == RowCategory::History && row.title == "1 cup to ml")
            .unwrap();
        let before = window.results.clone();
        window.selected = history_index;
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.input.text(), "1 c");
        assert_eq!(window.selected, history_index);
        assert_eq!(window.results, before);
        assert_eq!(window.history, history);

        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.visible = true;
        window.set_query("ann", &ctx);
        let app_index = window
            .results
            .iter()
            .position(|row| row.id == "app:annotate.desktop")
            .unwrap();
        assert_eq!(
            window
                .results
                .iter()
                .filter(|row| row.title == "Annotate")
                .count(),
            1
        );
        window.selected = app_index;
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        let KeyOutcome::Activate(activation) = outcome else {
            panic!("app recent query activation should launch the app");
        };
        assert!(matches!(activation.action, RowAction::Launch { .. }));
        assert!(activation.hide);
        assert!(!window.visible);
    }
    #[test]
    fn auto_commit_classifies_conversions_and_approved_bang_lookups() {
        let row = |id: &str, category: RowCategory| {
            let action = match category {
                RowCategory::Calc | RowCategory::Time => RowAction::Preview,
                _ => RowAction::Copy(id.to_string()),
            };
            LauncherRow::new(id, id, category).action(action)
        };
        for id in [
            "unit:1 cup = 250 mL",
            "calc:qalc",
            "calc:stub",
            "bang:!def:word",
            "bang:!tr:hi",
            "bang:port:22",
            "bang:b64",
            "bang:b64d",
            "bang:enc",
            "bang:dec",
            "bang:json",
            "bang:rgb",
            "bang:cron",
            "bang:jwt",
            "bang:epoch",
            "bang:sha",
            "bang:md5",
            "bang:uuid",
            "bang:wc",
            "bang:cc",
        ] {
            let category = if id.starts_with("bang:") {
                RowCategory::Bang
            } else {
                RowCategory::Calc
            };
            assert!(
                row_auto_commits(&row(id, category)),
                "{id} should auto-save"
            );
        }
        for id in [
            "shape:#ff0000",
            "time",
            "bang:!wiki:word",
            "bang:!g:word",
            "bang:!f:word",
            "bang:!gh:repo",
            "bang:!pac:pkg",
            "bang:!man:ls",
            "bang:py",
            "bang:grab",
            "bang:pick",
            "bang:mixer",
            "bang:kill:x",
            "bang:n:note",
            "bang:p:path",
            "bang:code:path",
            "bang:a:path",
        ] {
            let category = if id == "time" {
                RowCategory::Time
            } else if id.starts_with("shape:") {
                RowCategory::Calc
            } else {
                RowCategory::Bang
            };
            assert!(!row_auto_commits(&row(id, category)), "{id} needs Enter");
        }
        assert!(rows_settle_history(&[row("calc:qalc", RowCategory::Calc)]));
        assert!(rows_settle_history(&[row(
            "unit:1 cup = 250 mL",
            RowCategory::Calc
        )]));
        assert!(!rows_settle_history(&[row(
            "shape:#ff0000",
            RowCategory::Calc
        )]));
        assert!(!rows_settle_history(&[row("time", RowCategory::Time)]));
        assert!(rows_settle_history(&[row("bang:b64", RowCategory::Bang)]));
    }

    #[test]
    fn right_arrow_on_recent_row_fills_query_without_executing() {
        let mut fixture = Fixture::new("window-recent-right");
        std::fs::write(
            fixture.dir.join("apps/annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));
        let history = vec!["annotate".to_string(), "1 cup to ml".to_string()];
        let ctx = fixture.context(&history);
        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        let conversion = window
            .results
            .iter()
            .position(|row| row.title == "1 cup to ml")
            .unwrap();
        window.selected = conversion;
        let outcome = window.handle_key(Key::Right, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.input.text(), "1 cup to ml");
        assert_eq!(window.history, history);
        assert!(
            window
                .results
                .iter()
                .any(|row| row.action == RowAction::Preview)
        );
        let before = window.results.clone();
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.input.text(), "1 cup to ml");
        assert_eq!(window.results, before);
        assert_eq!(window.history, history);

        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        let app_row = window
            .results
            .iter()
            .position(|row| row.id == "app:annotate.desktop")
            .unwrap();
        window.selected = app_row;
        let outcome = window.handle_key(Key::Right, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.input.text(), "annotate");
        assert_eq!(window.history, history);
        assert!(
            window
                .results
                .iter()
                .any(|row| row.id == "app:annotate.desktop")
        );
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(
            matches!(outcome, KeyOutcome::Activate(activation) if matches!(activation.action, RowAction::Launch { .. }))
        );
        assert!(!window.visible);
    }
    #[test]
    fn empty_query_recent_conversion_and_plain_lookup_are_noops() {
        let fixture = Fixture::new("window-empty-recents-commit");
        let history = vec!["1 cup to ml".to_string(), "plain lookup".to_string()];
        let ctx = fixture.context(&history);
        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        assert_eq!(window.results[0].title, "1 cup to ml");
        assert_eq!(
            window.results[0].action,
            RowAction::CommitQuery("1 cup to ml".into())
        );
        let before = window.results.clone();
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert!(window.input.text().is_empty());
        assert_eq!(window.selected, 0);
        assert_eq!(window.results, before);
        assert_eq!(window.history, history);

        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        window.selected = 1;
        let before = window.results.clone();
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert!(window.input.text().is_empty());
        assert_eq!(window.selected, 1);
        assert_eq!(window.results, before);
        assert_eq!(window.results[1].title, "plain lookup");
        assert_eq!(window.history, history);
    }
    #[test]
    fn empty_query_shows_five_recents_and_commit_records_only_final_query() {
        let fixture = Fixture::new("window-empty-recents");
        let history = vec![
            "one".to_string(),
            "two".to_string(),
            "three".to_string(),
            "four".to_string(),
            "five".to_string(),
            "six".to_string(),
        ];
        let ctx = fixture.context(&history);
        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        assert_eq!(window.results.len(), 5);
        assert_eq!(window.results[0].title, "one");

        window.set_query("50 cup to ml", &ctx);
        window.set_query("500 cup to ml", &ctx);
        assert_eq!(window.history, history);
        let preview_index = window
            .results
            .iter()
            .position(|row| row.action == RowAction::Preview)
            .unwrap();
        let before = window.results.clone();
        window.selected = preview_index;
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.results, before);
        assert_eq!(window.history, history);
        window.tick(10_000);
        assert_eq!(window.history[0], "500 cup to ml");
        assert!(!window.history.iter().any(|entry| entry == "50 cup to ml"));
        assert_eq!(
            window
                .history
                .iter()
                .filter(|entry| *entry == "500 cup to ml")
                .count(),
            1
        );
    }

    #[test]
    fn empty_query_recent_app_activation_moves_its_query_to_front() {
        let mut fixture = Fixture::new("window-empty-app-recent");
        std::fs::write(
            fixture.dir.join("apps/annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));
        let history = vec!["other".to_string(), "annotate".to_string()];
        let ctx = fixture.context(&history);
        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        let app_index = window
            .results
            .iter()
            .position(|row| row.id == "app:annotate.desktop")
            .unwrap();
        window.selected = app_index;
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(
            matches!(outcome, KeyOutcome::Activate(activation) if matches!(activation.action, RowAction::Launch { .. }))
        );
        assert_eq!(window.history[0], "annotate");
        assert_eq!(window.history, vec!["annotate", "other"]);
    }

    #[test]
    fn enter_on_pending_recent_and_non_executable_rows_is_handled_without_mutation() {
        let fixture = Fixture::new("window-enter-noop-states");
        let history = vec!["50 cad to usd".to_string(), "plain lookup".to_string()];
        let ctx = fixture.context(&history);
        let mut window = LauncherWindow::new();
        window.history = history.clone();
        window.show(&ctx);
        let before = window.results.clone();
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert!(window.input.text().is_empty());
        assert_eq!(window.selected, 0);
        assert_eq!(window.results, before);
        assert_eq!(window.history, history);

        window.set_query("zzzz qqqq", &ctx);
        assert!(window.results.is_empty());
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.input.text(), "zzzz qqqq");
        assert_eq!(window.selected, 0);

        window.results = vec![
            LauncherRow::new("refuse", "Nothing to run", RowCategory::Bang)
                .action(RowAction::Refuse),
            LauncherRow::new("calc:qalc", "USD 34.8099", RowCategory::Calc)
                .action(RowAction::Preview),
            LauncherRow::new("set-query", "Fill query", RowCategory::History)
                .action(RowAction::SetQuery("fill me".into())),
        ];
        let rows = window.results.clone();
        for index in 0..3 {
            window.selected = index;
            let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
            assert!(matches!(outcome, KeyOutcome::Handled));
            assert!(window.visible);
            assert_eq!(window.results, rows);
            assert_eq!(window.selected, index);
            assert_eq!(window.input.text(), "zzzz qqqq");
        }
    }

    #[test]
    fn appearance_selection_colour_lands_in_the_render() {
        let mut fixture = Fixture::new("window-render-appearance");
        let mut window = LauncherWindow::new();
        window.visible = true;
        window.results = vec![emoji_row(8)];
        window.selected = 0;
        let target = RenderTarget::new(400.0, 300.0, 1.0);
        let base = window.render_png(target, &fixture.config).unwrap();
        fixture
            .config
            .set(
                "appearance.selectionColour",
                serde_json::json!("rgba(255, 0, 0, 0.5)"),
            )
            .unwrap();
        let red = window.render_png(target, &fixture.config).unwrap();
        assert_ne!(base, red);
        assert_eq!(red, window.render_png(target, &fixture.config).unwrap());
    }
}
