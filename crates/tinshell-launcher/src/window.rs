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

/// One touchpad scroll sample routed to the list or emoji grid.
pub struct TouchpadScroll<'a> {
    pub point: tinshell_draw::Point,
    pub dx: f64,
    pub dy: f64,
    pub source: tinshell_ui::scroll::ScrollSource,
    pub stop: bool,
    pub timestamp_ms: u64,
    pub width: f64,
    pub height: f64,
    pub store: &'a ConfigStore,
}

mod activation;
mod anim;
mod input;
mod layout;
mod render;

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

pub(crate) fn parse_paint(text: &str, fallback: Paint) -> Paint {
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

const ICON_GLYPHS: &[(&str, &str)] = &[
    ("insert-link", "\u{f0c1}"),
    ("folder", "\u{e5ff}"),
    ("folder-new", "\u{e5ff}"),
    ("folder-new-symbolic", "\u{e5ff}"),
    ("file", "\u{f15c}"),
    ("document-new", "\u{f15c}"),
    ("text-x-generic", "\u{f15c}"),
    ("firefox", "\u{e745}"),
    ("chromium", "\u{f268}"),
    ("accessories-calculator", "\u{f1ec}"),
    ("x-office-calendar", "\u{f073}"),
    ("appointment-soon", "\u{f073}"),
    ("clock", "\u{f073}"),
    ("utilities-terminal", "\u{f120}"),
    ("dialog-warning", "\u{f071}"),
    ("dialog-password", "\u{f023}"),
    ("security-high", "\u{f023}"),
    ("network-server", "\u{f233}"),
    ("camera-photo", "\u{f030}"),
    ("applications-graphics", "\u{f1fc}"),
    ("applications-development", "\u{f121}"),
    ("applications-multimedia", "\u{f03d}"),
    ("video-x-generic", "\u{f03d}"),
    ("package-x-generic", "\u{f1b2}"),
    ("system-search", "\u{f002}"),
    ("help-browser", "\u{f002}"),
    ("window-close", "\u{f00d}"),
    ("audio-volume-high", "\u{f028}"),
    ("document-open-recent", "\u{f1da}"),
    ("vscode", "\u{e70c}"),
];

fn icon_glyph(name: &str) -> &'static str {
    ICON_GLYPHS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, glyph)| *glyph)
        .unwrap_or("\u{f2db}")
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
mod tests;
