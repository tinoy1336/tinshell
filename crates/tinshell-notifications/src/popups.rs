//! Popup overlay stack, exit transitions, input region and rendering.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tinshell_ui::{HeadlessSurface, RenderTarget, TextStyleWeight, UiError};
use tinshell_window::{InputRegion, RectI};

use crate::card::{
    ActionButton, ActionLayout, CardImageOptions, CardLayout, CardVariant, CardVisualState,
    action_button_width, card_action_buttons, copy_code, plain_body, relative_time, thumbnail_box,
};
use crate::notifd::NotificationEntry;
use crate::paint::{Rect2, measure_text_width_weight, measure_wrapped_height};
use crate::style::NotificationStyle;

/// Top margin of the popup column, matching the v1 column's 8 px inset.
pub const POPUP_MARGIN_TOP: f64 = 8.0;
/// Popup action button height.
pub(crate) const POPUP_BUTTON_HEIGHT: f64 = 32.0;
/// Extra time a collapsed slot stays before it is dropped.
pub const COLLAPSE_LINGER_MS: u64 = 40;
/// Frame interval for popup entrance and exit transitions.
pub const FRAME_INTERVAL_MS: u64 = 16;
/// Minimum swipe threshold in logical pixels.
pub const SWIPE_MIN_PX: f64 = 80.0;

const POPUP_CARD_PAD_X: f64 = 12.0;
const POPUP_CARD_PAD_Y: f64 = 6.0;
const POPUP_HEAD_PAD_X: f64 = 8.0;
const POPUP_HEAD_MARGIN_BOTTOM: f64 = 2.0;
const POPUP_HEAD_GAP: f64 = 8.0;
const POPUP_HEADER_ICON: f64 = 18.0;
const POPUP_CLOSE_ALLOC_WIDTH: f64 = 8.0;
const POPUP_HEADER_HEIGHT: f64 = 22.0;
const POPUP_MAIN_TOP: f64 = 30.0;
const POPUP_MAIN_PAD: f64 = 8.0;
const POPUP_TEXT_PAD_X: f64 = 4.0;
const POPUP_BODY_TOP: f64 = 38.0;
const POPUP_THUMB_GAP: f64 = 12.0;
const POPUP_ACTION_PAD_TOP: f64 = 4.0;
const POPUP_ACTION_PAD_BOTTOM: f64 = 8.0;
const POPUP_ACTION_PAD_X: f64 = 8.0;
const POPUP_ACTION_GAP: f64 = 4.0;
const POPUP_MAX_CHARS: usize = 30;
const POPUP_MAX_ACTION_COLUMNS: usize = 7;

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

/// One active popup card.
#[derive(Debug, Clone, PartialEq)]
pub struct PopupCardState {
    pub id: u32,
    pub created_ms: u64,
}

/// One card collapsing out of the stack.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitingCard {
    pub id: u32,
    pub entry: NotificationEntry,
    pub started_ms: u64,
    pub duration_ms: u64,
    pub slot_height: f64,
}

struct PopupButton {
    button: ActionButton,
    width: f64,
}

trait PopupButtonExt {
    fn action_row_natural(&self) -> f64;
    fn rows(&self, max_per_line: usize) -> Vec<Vec<usize>>;
}

impl PopupButtonExt for [PopupButton] {
    fn action_row_natural(&self) -> f64 {
        if self.is_empty() {
            return POPUP_ACTION_PAD_X * 2.0;
        }
        let max_per_line = self.len().clamp(1, POPUP_MAX_ACTION_COLUMNS);
        let mut widest = POPUP_ACTION_PAD_X * 2.0;
        for chunk in self.chunks(max_per_line) {
            let buttons: f64 = chunk.iter().map(|button| button.width).sum();
            let gaps = chunk.len().saturating_sub(1) as f64 * POPUP_ACTION_GAP;
            widest = widest.max(POPUP_ACTION_PAD_X * 2.0 + buttons + gaps);
        }
        widest
    }

    fn rows(&self, max_per_line: usize) -> Vec<Vec<usize>> {
        let columns = max_per_line.clamp(1, POPUP_MAX_ACTION_COLUMNS);
        self.iter()
            .enumerate()
            .fold(Vec::<Vec<usize>>::new(), |mut rows, (index, _)| {
                if index % columns == 0 {
                    rows.push(Vec::new());
                }
                if let Some(row) = rows.last_mut() {
                    row.push(index);
                }
                rows
            })
    }
}

fn popup_text_width(text: &str, size: f64, weight: TextStyleWeight) -> f64 {
    measure_text_width_weight(text, size, weight).ceil()
}

fn popup_max_chars_width(size: f64, weight: TextStyleWeight) -> f64 {
    let marker = "M".repeat(POPUP_MAX_CHARS);
    measure_text_width_weight(&marker, size, weight).ceil()
}

pub(crate) fn popup_app_name(entry: &NotificationEntry) -> String {
    let app = entry.app_name.trim();
    if !app.is_empty() {
        return app.to_string();
    }
    entry
        .desktop_entry
        .as_deref()
        .map(str::trim)
        .filter(|desktop| !desktop.is_empty())
        .unwrap_or("")
        .to_string()
}

fn popup_summary_natural_width(entry: &NotificationEntry, style: &NotificationStyle) -> f64 {
    if entry.summary.is_empty() {
        return 0.0;
    }
    let natural = popup_text_width(
        &entry.summary,
        style.summary_font_size,
        TextStyleWeight::Bold,
    );
    natural.min(popup_max_chars_width(
        style.summary_font_size,
        TextStyleWeight::Bold,
    ))
}

fn popup_header_natural_width(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_sec: i64,
) -> f64 {
    let app_name = popup_app_name(entry);
    let mut widths = vec![POPUP_HEADER_ICON];
    if !app_name.is_empty() {
        widths.push(popup_text_width(&app_name, 12.0, TextStyleWeight::Normal));
    }
    widths.push(popup_summary_natural_width(entry, style));
    widths.push(popup_text_width(
        &relative_time(now_sec, entry.time),
        style.time_font_size,
        TextStyleWeight::Normal,
    ));
    widths.push(POPUP_CLOSE_ALLOC_WIDTH);
    let children: f64 = widths.iter().sum();
    let gaps = widths.len().saturating_sub(1) as f64 * POPUP_HEAD_GAP;
    POPUP_HEAD_PAD_X * 2.0 + children + gaps
}

fn popup_buttons(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
) -> (Vec<PopupButton>, usize, bool) {
    let buttons = card_action_buttons(entry, live, style);
    let copy_slots = usize::from(copy_code(entry, style).is_some());
    let action_slots = if live { entry.actions.len() } else { 0 } + copy_slots;
    let has_action_row = !buttons.is_empty() || action_slots > 0;
    let max_per_line = action_slots
        .max(buttons.len())
        .clamp(1, POPUP_MAX_ACTION_COLUMNS);
    let measured = buttons
        .into_iter()
        .map(|button| {
            let width = action_button_width(&button.label);
            PopupButton { button, width }
        })
        .collect();
    (measured, max_per_line, has_action_row)
}

/// Plain body used for both layout measurement and popup painting.
pub(crate) fn popup_display_body(entry: &NotificationEntry) -> String {
    let plain = plain_body(&entry.body);
    if plain.is_empty() {
        entry.body.clone()
    } else {
        plain
    }
}

fn popup_card_natural_width(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
    now_sec: i64,
    options: CardImageOptions,
) -> f64 {
    let thumb = options
        .popup_image_size
        .filter(|_| entry.image.is_some())
        .map(|(w, h)| thumbnail_box(w, h, style.thumbnail_size));
    let head_natural = popup_header_natural_width(entry, style, now_sec);
    let body_text = popup_display_body(entry);
    let body_trimmed = body_text.trim();
    let body_natural = if body_trimmed.is_empty() {
        0.0
    } else {
        popup_text_width(body_trimmed, style.body_font_size, TextStyleWeight::Normal).min(
            popup_max_chars_width(style.body_font_size, TextStyleWeight::Normal),
        )
    };
    let main_natural = POPUP_MAIN_PAD * 2.0 + POPUP_TEXT_PAD_X * 2.0 + body_natural;
    let (buttons, _, has_action_row) = popup_buttons(entry, live, style);
    let actions_natural = if has_action_row {
        buttons.action_row_natural()
    } else {
        0.0
    };
    let content_natural = head_natural.max(main_natural).max(actions_natural);
    let shift = thumb.map(|(w, _)| w + POPUP_THUMB_GAP).unwrap_or(0.0);
    let row_natural = shift + content_natural;
    (row_natural + POPUP_CARD_PAD_X * 2.0).max(style.popup_width)
}

/// Natural width of one popup card.
pub(crate) fn popup_card_width(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_sec: i64,
    options: CardImageOptions,
) -> f64 {
    popup_card_natural_width(entry, true, style, now_sec, options)
}

/// Lay out one popup card with v1 auto height: header, wrapped body, action
/// rows and optional thumbnail. Returns absolute surface coordinates.
pub(crate) struct PopupCardSpec<'a> {
    pub(crate) entry: &'a NotificationEntry,
    pub(crate) live: bool,
    pub(crate) style: &'a NotificationStyle,
    pub(crate) now_sec: i64,
    pub(crate) column_width: f64,
    pub(crate) origin_x: f64,
    pub(crate) origin_y: f64,
    pub(crate) options: CardImageOptions,
}

pub(crate) fn popup_card_layout(spec: PopupCardSpec<'_>) -> CardLayout {
    let PopupCardSpec {
        entry,
        live,
        style,
        now_sec,
        column_width,
        origin_x,
        origin_y,
        options,
    } = spec;
    let card_width = column_width.max(80.0);
    let thumb = options
        .popup_image_size
        .filter(|_| entry.image.is_some())
        .map(|(w, h)| thumbnail_box(w, h, style.thumbnail_size));
    let shift = thumb.map(|(w, _)| w + POPUP_THUMB_GAP).unwrap_or(0.0);
    let row_width = (card_width - POPUP_CARD_PAD_X * 2.0).max(1.0);
    let content_width = (row_width - shift).max(1.0);
    let content_x = origin_x + POPUP_CARD_PAD_X + shift;
    let header = popup_card_header_layout(PopupHeaderSpec {
        entry,
        style,
        now_sec,
        origin_x,
        origin_y,
        card_width,
        content_x,
        content_width,
    });

    let main_y = origin_y + POPUP_MAIN_TOP;
    let body_width = (content_width - 24.0).max(1.0);
    let body_text = popup_display_body(entry);
    let body_trimmed = body_text.trim();
    let body_height = if body_trimmed.is_empty() {
        0.0
    } else {
        measure_wrapped_height(
            body_trimmed,
            style.body_font_size,
            TextStyleWeight::Normal,
            body_width,
        )
    };
    let main_height = body_height + POPUP_MAIN_PAD * 2.0;
    let body_x = origin_x + 24.0 + shift;
    let body = Rect2::new(body_x, origin_y + POPUP_BODY_TOP, body_width, body_height);

    let (buttons, max_per_line, has_action_row) = popup_buttons(entry, live, style);
    let action_rows = buttons.rows(max_per_line);
    let action_row_height = if has_action_row {
        let lines = action_rows.len() as f64;
        POPUP_ACTION_PAD_TOP
            + lines * POPUP_BUTTON_HEIGHT
            + (lines - 1.0).max(0.0) * POPUP_ACTION_GAP
            + POPUP_ACTION_PAD_BOTTOM
    } else {
        0.0
    };
    let actions_top = main_y + main_height;
    let actions = popup_action_layouts(&buttons, &action_rows, origin_x, actions_top, shift);
    let content_height =
        POPUP_HEADER_HEIGHT + POPUP_HEAD_MARGIN_BOTTOM + main_height + action_row_height;
    let thumb_height = thumb.map(|(_, h)| h).unwrap_or(0.0);
    let row_height = content_height.max(thumb_height);
    let card_height = POPUP_CARD_PAD_Y * 2.0 + row_height;
    let card = Rect2::new(origin_x, origin_y, card_width, card_height);
    let main = Rect2::new(content_x, main_y, content_width, main_height);
    let body_image = thumb.map(|(w, h)| {
        Rect2::new(
            origin_x + POPUP_CARD_PAD_X,
            origin_y + POPUP_CARD_PAD_Y,
            w,
            h,
        )
    });
    CardLayout {
        entry_id: entry.id,
        card,
        head: header.head,
        header_icon: header.header_icon,
        app_name: header.app_name,
        summary: header.summary,
        time: header.time,
        close: header.close,
        main,
        sender_image: None,
        text_box: Rect2::new(body.x, body.y, body.width, body.height),
        body,
        progress: None,
        body_image,
        actions,
        variant: CardVariant::Popup,
    }
}

struct PopupCardHeaderLayout {
    head: Rect2,
    header_icon: Rect2,
    app_name: Option<Rect2>,
    summary: Rect2,
    time: Rect2,
    close: Rect2,
}

struct PopupHeaderSpec<'a> {
    entry: &'a NotificationEntry,
    style: &'a NotificationStyle,
    now_sec: i64,
    origin_x: f64,
    origin_y: f64,
    card_width: f64,
    content_x: f64,
    content_width: f64,
}

fn popup_card_header_layout(spec: PopupHeaderSpec<'_>) -> PopupCardHeaderLayout {
    let PopupHeaderSpec {
        entry,
        style,
        now_sec,
        origin_x,
        origin_y,
        card_width,
        content_x,
        content_width,
    } = spec;
    let head_x = content_x;
    let head_y = origin_y + POPUP_CARD_PAD_Y;
    let head = Rect2::new(head_x, head_y, content_width, POPUP_HEADER_HEIGHT);
    let inner_x = content_x + POPUP_HEAD_PAD_X;
    let header_icon = Rect2::new(
        inner_x,
        head_y + (POPUP_HEADER_HEIGHT - POPUP_HEADER_ICON) / 2.0,
        POPUP_HEADER_ICON,
        POPUP_HEADER_ICON,
    );
    let app_label = popup_app_name(entry);
    let mut cursor_x = inner_x + POPUP_HEADER_ICON + POPUP_HEAD_GAP;
    let app_name = if app_label.is_empty() {
        None
    } else {
        let width = popup_text_width(&app_label, 12.0, TextStyleWeight::Normal);
        let rect = Rect2::new(cursor_x, head_y, width, POPUP_HEADER_HEIGHT);
        cursor_x += width + POPUP_HEAD_GAP;
        Some(rect)
    };
    let time_text = relative_time(now_sec, entry.time);
    let time_width = popup_text_width(&time_text, style.time_font_size, TextStyleWeight::Normal);
    let close_x = origin_x + card_width - 28.0;
    let time_right = (origin_x + card_width - 28.0 - POPUP_HEAD_GAP).max(cursor_x);
    let time_x = (time_right - time_width).max(cursor_x);
    let time = Rect2::new(time_x, head_y, time_width, POPUP_HEADER_HEIGHT);
    let summary_right = (time_x - POPUP_HEAD_GAP).max(cursor_x);
    let summary = Rect2::new(
        cursor_x,
        head_y,
        (summary_right - cursor_x).max(1.0),
        POPUP_HEADER_HEIGHT,
    );
    let close = Rect2::new(close_x, origin_y + POPUP_CARD_PAD_Y, 22.0, 22.0);
    PopupCardHeaderLayout {
        head,
        header_icon,
        app_name,
        summary,
        time,
        close,
    }
}

fn popup_action_layouts(
    buttons: &[PopupButton],
    action_rows: &[Vec<usize>],
    origin_x: f64,
    actions_top: f64,
    shift: f64,
) -> Vec<ActionLayout> {
    let start_x = origin_x + POPUP_CARD_PAD_X + POPUP_ACTION_PAD_X + shift;
    let mut actions = Vec::new();
    for (line_index, row) in action_rows.iter().enumerate() {
        let mut x = start_x;
        let line_y = actions_top
            + POPUP_ACTION_PAD_TOP
            + line_index as f64 * (POPUP_BUTTON_HEIGHT + POPUP_ACTION_GAP);
        for index in row {
            let button = &buttons[*index];
            actions.push(ActionLayout {
                button: button.button.clone(),
                rect: Rect2::new(x, line_y, button.width, POPUP_BUTTON_HEIGHT),
            });
            x += button.width + POPUP_ACTION_GAP;
        }
    }
    actions
}

/// Pointer target inside the popup stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupTarget {
    Card,
    Close,
    Action(usize),
}

/// Hovered target on one popup card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupHover {
    pub card_id: u32,
    pub target: PopupTarget,
}

/// Popup overlay state.
#[derive(Debug, Clone, Default)]
pub struct PopupSurfaceState {
    cards: Vec<PopupCardState>,
    exiting: Vec<ExitingCard>,
    pub visible: bool,
    pub column: Rect2,
    pub hovered: Option<PopupHover>,
    pub swipe: Option<(u32, f64)>,
    pub image_sizes: BTreeMap<u32, (u32, u32)>,
    image_sources: BTreeMap<u32, String>,
    known: BTreeMap<u32, NotificationEntry>,
}

/// Rendered active card in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PopupCardFrame {
    pub id: u32,
    pub layout: CardLayout,
    pub visual: CardVisualState,
    pub entry: NotificationEntry,
}

/// Rendered collapsing card in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitingFrame {
    pub id: u32,
    pub layout: CardLayout,
    pub visual: CardVisualState,
    pub entry: NotificationEntry,
    pub slot_rect: Rect2,
}

/// One input-region rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Computed popup frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PopupFrame {
    pub visible: bool,
    pub cards: Vec<PopupCardFrame>,
    pub exiting: Vec<ExitingFrame>,
    pub column: Rect2,
    pub input_region: Option<InputRect>,
}

impl PopupSurfaceState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn card_ids(&self) -> Vec<u32> {
        self.cards.iter().map(|card| card.id).collect()
    }

    /// True while an active or collapsing card still has animation frames.
    pub fn has_animations(&self) -> bool {
        !self.cards.is_empty() || !self.exiting.is_empty()
    }

    pub fn exiting_ids(&self) -> Vec<u32> {
        self.exiting.iter().map(|card| card.id).collect()
    }

    pub fn set_image_size(&mut self, id: u32, width: u32, height: u32) {
        self.image_sizes.insert(id, (width, height));
    }

    /// Decode the dimensions of each active card's image so the popup
    /// thumbnail keeps its aspect. Missing or undecodable files leave no box.
    pub fn resolve_images(&mut self, entries: &[NotificationEntry], style: &NotificationStyle) {
        let ids: BTreeSet<u32> = entries.iter().map(|entry| entry.id).collect();
        self.image_sizes
            .retain(|id, _| ids.contains(id) || self.known.contains_key(id));
        self.image_sources
            .retain(|id, _| ids.contains(id) || self.known.contains_key(id));
        let cap = (style.thumbnail_size * 2.0).max(1.0) as i32;
        for entry in entries {
            let Some(path) = entry.image.as_deref().filter(|path| !path.is_empty()) else {
                self.image_sizes.remove(&entry.id);
                self.image_sources.remove(&entry.id);
                continue;
            };
            if self.image_sources.get(&entry.id).map(String::as_str) == Some(path) {
                continue;
            }
            match crate::image_cache::load_still_capped(Path::new(path), cap, cap) {
                Ok(surface) => {
                    self.image_sources.insert(entry.id, path.to_string());
                    self.image_sizes.insert(
                        entry.id,
                        (
                            u32::try_from(surface.width()).unwrap_or(0).max(1),
                            u32::try_from(surface.height()).unwrap_or(0).max(1),
                        ),
                    );
                }
                Err(_) => {
                    self.image_sources.remove(&entry.id);
                    self.image_sizes.remove(&entry.id);
                }
            }
        }
    }

    pub(crate) fn image_options(&self, entry: &NotificationEntry) -> CardImageOptions {
        CardImageOptions {
            popup_image_size: entry
                .image
                .as_ref()
                .and_then(|_| self.image_sizes.get(&entry.id).copied()),
            sender_image_present: false,
        }
    }

    fn column_width(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
    ) -> f64 {
        entries
            .iter()
            .map(|entry| popup_card_width(entry, style, now_sec, self.image_options(entry)))
            .chain(self.exiting.iter().map(|card| {
                popup_card_width(&card.entry, style, now_sec, self.image_options(&card.entry))
            }))
            .fold(style.popup_width, f64::max)
    }

    /// Reconcile active cards with the store's popup order. New ids enter,
    /// missing ids start collapsing, and spent collapses are dropped.
    pub fn reconcile(
        &mut self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
    ) {
        let ids: Vec<u32> = entries.iter().map(|entry| entry.id).collect();
        for entry in entries {
            self.known.insert(entry.id, entry.clone());
        }
        let before: Vec<u32> = self.cards.iter().map(|card| card.id).collect();
        let now_sec = now_ms.div_euclid(1000) as i64;
        let removal_width = entries
            .iter()
            .map(|entry| popup_card_width(entry, style, now_sec, self.image_options(entry)))
            .chain(
                before
                    .iter()
                    .filter_map(|id| self.known.get(id))
                    .map(|entry| {
                        popup_card_width(entry, style, now_sec, self.image_options(entry))
                    }),
            )
            .chain(self.exiting.iter().map(|card| {
                popup_card_width(&card.entry, style, now_sec, self.image_options(&card.entry))
            }))
            .fold(style.popup_width, f64::max);
        let kept: Vec<PopupCardState> = self
            .cards
            .drain(..)
            .filter(|card| ids.contains(&card.id))
            .collect();
        // Start exits for cards that disappeared from the active order.
        for old_id in before {
            if ids.contains(&old_id) || self.exiting.iter().any(|card| card.id == old_id) {
                continue;
            }
            if let Some(entry) = self.known.get(&old_id).cloned() {
                let layout = popup_card_layout(PopupCardSpec {
                    entry: &entry,
                    live: true,
                    style,
                    now_sec,
                    column_width: removal_width,
                    origin_x: 0.0,
                    origin_y: 0.0,
                    options: self.image_options(&entry),
                });
                self.exiting.push(ExitingCard {
                    id: old_id,
                    entry,
                    started_ms: now_ms,
                    duration_ms: style.transition_ms.max(0.0).round() as u64,
                    slot_height: layout.card.height + style.popup_spacing,
                });
            }
        }
        let mut next_cards = Vec::new();
        for id in ids {
            if let Some(existing) = kept.iter().find(|card| card.id == id) {
                next_cards.push(existing.clone());
            } else {
                next_cards.push(PopupCardState {
                    id,
                    created_ms: now_ms,
                });
            }
        }
        self.cards = next_cards;
        self.tick(now_ms);
        self.known.retain(|id, _| {
            self.cards.iter().any(|card| card.id == *id)
                || self.exiting.iter().any(|card| card.id == *id)
        });
        self.sync_column(entries, style, now_ms);
    }

    /// Earliest frame or drop deadline for active and exiting transitions.
    pub fn next_animation_deadline_ms(
        &self,
        style: &NotificationStyle,
        now_ms: u64,
    ) -> Option<u64> {
        let transition_ms = style.transition_ms.max(0.0).round() as u64;
        let mut next: Option<u64> = None;
        let mut merge = |deadline: u64| {
            next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
        };
        if transition_ms > 0 {
            for card in &self.cards {
                let end = card.created_ms.saturating_add(transition_ms);
                if let Some(deadline) = frame_deadline(card.created_ms, now_ms, end) {
                    merge(deadline);
                }
            }
        }
        for card in &self.exiting {
            let collapse_end = card.started_ms.saturating_add(card.duration_ms);
            let drop_ms = collapse_end.saturating_add(COLLAPSE_LINGER_MS);
            if let Some(deadline) = frame_deadline(card.started_ms, now_ms, collapse_end) {
                merge(deadline);
            } else if now_ms < drop_ms {
                merge(drop_ms);
            } else {
                merge(now_ms);
            }
        }
        next
    }

    /// Drop collapses whose linger window has elapsed.
    pub fn tick(&mut self, now_ms: u64) {
        self.exiting.retain(|card| {
            now_ms
                < card
                    .started_ms
                    .saturating_add(card.duration_ms + COLLAPSE_LINGER_MS)
        });
        self.visible = !self.cards.is_empty() || !self.exiting.is_empty();
        self.known.retain(|id, _| {
            self.cards.iter().any(|card| card.id == *id)
                || self.exiting.iter().any(|card| card.id == *id)
        });
        if let Some((id, _)) = self.swipe
            && !self.cards.iter().any(|card| card.id == id)
        {
            self.swipe = None;
        }
    }

    fn sync_column(
        &mut self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
    ) {
        let now_sec = now_ms.div_euclid(1000) as i64;
        let width = self.column_width(entries, style, now_sec);
        let mut height = 0.0;
        for card in &self.cards {
            if let Some(entry) = entries.iter().find(|entry| entry.id == card.id) {
                let layout = popup_card_layout(PopupCardSpec {
                    entry,
                    live: true,
                    style,
                    now_sec,
                    column_width: width,
                    origin_x: 0.0,
                    origin_y: 0.0,
                    options: self.image_options(entry),
                });
                height += layout.card.height + style.popup_spacing;
            }
        }
        for card in &self.exiting {
            let t = if card.duration_ms == 0 {
                1.0
            } else {
                ((now_ms.saturating_sub(card.started_ms)) as f64 / card.duration_ms as f64)
                    .clamp(0.0, 1.0)
            };
            height += card.slot_height * (1.0 - t);
        }
        self.column = Rect2::new(0.0, POPUP_MARGIN_TOP, width, height.max(0.0));
    }

    /// Compute one frame in output coordinates for an output width.
    pub fn frame(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
    ) -> PopupFrame {
        let now_sec = now_ms.div_euclid(1000) as i64;
        let width = self.column_width(entries, style, now_sec);
        let column_x = ((surface_width - width) / 2.0).max(0.0).round();
        let mut frame = PopupFrame {
            visible: self.visible,
            ..PopupFrame::default()
        };
        let mut y = POPUP_MARGIN_TOP;
        for card_state in &self.cards {
            let Some(entry) = entries.iter().find(|entry| entry.id == card_state.id) else {
                continue;
            };
            let layout = popup_card_layout(PopupCardSpec {
                entry,
                live: true,
                style,
                now_sec,
                column_width: width,
                origin_x: column_x,
                origin_y: y,
                options: self.image_options(entry),
            });
            let transition = style.transition_ms.max(0.0);
            let elapsed = now_ms.saturating_sub(card_state.created_ms) as f64;
            let t = if transition <= 0.0 {
                1.0
            } else {
                (elapsed / transition).clamp(0.0, 1.0)
            };
            let alpha = 1.0 - (1.0 - t) * (1.0 - t);
            let mut visual = CardVisualState {
                opacity: alpha,
                ..CardVisualState::default()
            };
            if let Some(swipe_id) = self.swipe
                && swipe_id.0 == entry.id
            {
                let threshold = SWIPE_MIN_PX.max((width / 3.0).round());
                visual.swipe_fade = (1.0 - swipe_id.1.abs() / threshold).max(0.3);
            }
            if let Some(hover) = self.hovered
                && hover.card_id == entry.id
            {
                match hover.target {
                    PopupTarget::Card => {}
                    PopupTarget::Close => visual.close_hovered = true,
                    PopupTarget::Action(index) => visual.hovered_action = Some(index),
                }
            }
            frame.cards.push(PopupCardFrame {
                id: entry.id,
                layout: layout.clone(),
                visual,
                entry: entry.clone(),
            });
            y += layout.card.height + style.popup_spacing;
        }
        for card in &self.exiting {
            let t = if card.duration_ms == 0 {
                1.0
            } else {
                ((now_ms.saturating_sub(card.started_ms)) as f64 / card.duration_ms as f64)
                    .clamp(0.0, 1.0)
            };
            let slot_height = card.slot_height * (1.0 - t);
            let layout = popup_card_layout(PopupCardSpec {
                entry: &card.entry,
                live: true,
                style,
                now_sec,
                column_width: width,
                origin_x: column_x,
                origin_y: y,
                options: self.image_options(&card.entry),
            });
            let visual = CardVisualState {
                opacity: if card.duration_ms == 0 { 0.0 } else { 1.0 - t },
                translate_y: -(card.slot_height * t),
                ..CardVisualState::default()
            };
            frame.exiting.push(ExitingFrame {
                id: card.id,
                layout,
                visual,
                entry: card.entry.clone(),
                slot_rect: Rect2::new(column_x, y, width, slot_height.max(0.0)),
            });
            y += slot_height;
        }
        frame.column = Rect2::new(column_x, POPUP_MARGIN_TOP, width, y - POPUP_MARGIN_TOP);
        frame.input_region = frame.visible.then(|| InputRect {
            x: frame.column.x.round() as i32,
            y: frame.column.y.round() as i32,
            width: frame.column.width.round() as i32,
            height: frame.column.height.round() as i32,
        });
        frame
    }

    /// Layer-shell height for the current popup content: top margin, active
    /// cards and the visible part of any collapsing slots.
    pub fn layer_surface_height(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
    ) -> u32 {
        let frame = self.frame(entries, style, now_ms, surface_width);
        frame.column.bottom().ceil().max(1.0) as u32
    }

    /// Map one pointer position to a popup target.
    pub fn hit_test(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        surface_width: f64,
        x: f64,
        y: f64,
    ) -> Option<PopupHover> {
        let frame = self.frame(entries, style, now_ms, surface_width);
        for card in frame.cards.iter().rev() {
            if !card.layout.card.contains(x, y) {
                continue;
            }
            if card.layout.close.contains(x, y) {
                return Some(PopupHover {
                    card_id: card.id,
                    target: PopupTarget::Close,
                });
            }
            for (index, action) in card.layout.actions.iter().enumerate() {
                if action.rect.contains(x, y) {
                    return Some(PopupHover {
                        card_id: card.id,
                        target: PopupTarget::Action(index),
                    });
                }
            }
            return Some(PopupHover {
                card_id: card.id,
                target: PopupTarget::Card,
            });
        }
        None
    }

    /// Set swipe fade progress from a horizontal drag offset.
    pub fn set_swipe(&mut self, id: u32, dx: f64, style: &NotificationStyle) {
        let threshold = SWIPE_MIN_PX.max((style.popup_width / 3.0).round());
        let fade = (1.0 - dx.abs() / threshold).max(0.3);
        self.swipe = Some((id, dx));
        let _ = fade;
    }

    /// True when a released swipe passes the dismiss threshold.
    pub fn swipe_passes(dx: f64, style: &NotificationStyle) -> bool {
        let threshold = SWIPE_MIN_PX.max((style.popup_width / 3.0).round());
        dx.abs() >= threshold
    }

    /// Render the popup stack to an ARGB32 surface.
    pub fn render_surface(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        scale: f64,
        surface_width: f64,
        surface_height: f64,
    ) -> Result<cairo::ImageSurface, UiError> {
        let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
        HeadlessSurface::render(target, |canvas| {
            crate::v1_render::paint_popups_with(
                canvas,
                self,
                entries,
                style,
                now_ms,
                surface_width,
            );
        })
    }

    /// Render the popup stack to PNG bytes.
    pub fn render_png(
        &self,
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        now_ms: u64,
        scale: f64,
        surface_width: f64,
        surface_height: f64,
    ) -> Result<Vec<u8>, UiError> {
        let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
        HeadlessSurface::render_png(target, |canvas| {
            crate::v1_render::paint_popups_with(
                canvas,
                self,
                entries,
                style,
                now_ms,
                surface_width,
            );
        })
    }
}

/// Rounded-rectangle blur region for the visible popup cards.
/// Sending this region through `ext_background_effect_v1` limits blur to the
/// cards' painted rounded shapes without corner or gap backing.
pub fn popup_blur_region(frame: &PopupFrame, radius: f64) -> InputRegion {
    let mut region = InputRegion::new();
    if !frame.visible {
        return region;
    }
    for card in &frame.cards {
        add_rounded_rect_region(&mut region, card.layout.card, radius);
    }
    for exiting in &frame.exiting {
        // Blur only the part of the collapsing card still inside its slot so
        // the vacated area below the shrinking card stays unblurred.
        let rect = Rect2::new(
            exiting.layout.card.x,
            exiting.layout.card.y + exiting.visual.translate_y,
            exiting.layout.card.width,
            exiting.layout.card.height,
        );
        add_rounded_rect_region_clipped(&mut region, rect, radius, exiting.slot_rect);
    }
    region
}

fn add_rounded_rect_region(region: &mut InputRegion, rect: Rect2, radius: f64) {
    add_rounded_rect_region_clipped(region, rect, radius, rect);
}

fn add_rounded_rect_region_clipped(
    region: &mut InputRegion,
    rect: Rect2,
    radius: f64,
    clip: Rect2,
) {
    let left = rect.x;
    let right = rect.right();
    let top = rect.y;
    let bottom = rect.bottom();
    if right <= left || bottom <= top || clip.right() <= clip.x || clip.bottom() <= clip.y {
        return;
    }
    let radius = radius.clamp(0.0, rect.width.min(rect.height) / 2.0);
    let clip_left = clip.x.ceil() as i32;
    let clip_right = clip.right().floor() as i32;
    let first_row = top.floor() as i32;
    let last_row = bottom.ceil() as i32;
    let mut run: Option<(i32, i32, i32, i32)> = None;
    for row in first_row..last_row {
        let cy = f64::from(row) + 0.5;
        if cy <= top || cy >= bottom || cy <= clip.y || cy >= clip.bottom() {
            continue;
        }
        let d = (cy - top).min(bottom - cy);
        let inset = if radius > 0.0 && d < radius {
            let dy = radius - d;
            radius - (radius * radius - dy * dy).max(0.0).sqrt()
        } else {
            0.0
        };
        let l = ((left + inset).ceil() as i32).max(clip_left);
        let rgt = ((right - inset).floor() as i32).min(clip_right);
        if rgt <= l {
            continue;
        }
        if let Some((rl, rr, _start, end)) = &mut run
            && *rl == l
            && *rr == rgt
            && *end == row
        {
            *end = row + 1;
            continue;
        }
        if let Some((rl, rr, start, end)) = run.take() {
            region.add(RectI::new(rl, start, rr - rl, end - start));
        }
        run = Some((l, rgt, row, row + 1));
    }
    if let Some((l, rgt, start, end)) = run {
        region.add(RectI::new(l, start, rgt - l, end - start));
    }
}

/// Render one popup card phase standalone for comparison tests.
pub fn render_popup_card_phase(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_ms: u64,
    surface_width: f64,
    surface_height: f64,
    scale: f64,
) -> Result<Vec<u8>, UiError> {
    let mut state = PopupSurfaceState::new();
    let created = now_ms.saturating_sub(style.transition_ms.max(0.0).round() as u64);
    state.reconcile(std::slice::from_ref(entry), style, created);
    state.render_png(
        std::slice::from_ref(entry),
        style,
        now_ms,
        scale,
        surface_width,
        surface_height,
    )
}

#[cfg(test)]
#[path = "popups_tests.rs"]
mod tests;
